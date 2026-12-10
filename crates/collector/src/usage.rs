//! Turns readings of every process's times into each program's work per minute, and notices
//! programs that keep the computer busy (docs/adr/0004-app-usage.md).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use domain::{AppUsage, Program, Timestamp};

use crate::source::ProcessReading;

/// Programs kept per minute; the rest become one row.
pub(crate) const KEPT_PROGRAMS: usize = 20;
/// A program is heavy when it keeps at least this many processor cores busy on average...
const HEAVY_CORES: f64 = 1.0;
/// ...or its busiest GPU engine at least this busy...
const HEAVY_GPU: f64 = 0.3;
/// ...for this many readings in a row.
pub(crate) const HEAVY_READINGS: u32 = 5;

/// A program that has kept the computer busy on battery for a while.
#[derive(Clone, Debug, PartialEq)]
pub struct Heavy {
    pub program: Program,
    /// Readings in a row it was heavy in; one a minute by default.
    pub readings: u32,
    /// Processor cores it kept busy on average over the last reading.
    pub cores: f64,
    /// How busy its busiest GPU engine was over the last reading, 0 to 1, when known.
    pub gpu: Option<f64>,
}

/// One process as last read.
#[derive(Clone)]
struct Seen {
    program: Option<Program>,
    cpu: Duration,
}

struct Baseline {
    at: Instant,
    processes: HashMap<(u32, u64), Seen>,
    gpu: Option<HashMap<u32, Duration>>,
    busy: Option<Duration>,
}

/// What one reading after another gives.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Minute {
    pub(crate) rows: Vec<AppUsage>,
    pub(crate) heavy: Vec<Heavy>,
}

#[derive(Default)]
pub(crate) struct Tracker {
    last: Option<Baseline>,
    streaks: HashMap<Program, u32>,
}

impl Tracker {
    /// Forgets the last reading and every streak: after sleep, on AC, or when readings stop.
    pub(crate) fn reset(&mut self) {
        self.last = None;
        self.streaks.clear();
    }

    /// Takes a reading made at `now` (`at` on the wall clock). With a reading `expected` ago
    /// before it, returns each program's work in between; an interval much longer than
    /// expected (the computer slept, the collector stalled) gives nothing and starts over.
    pub(crate) fn read(
        &mut self,
        now: Instant,
        at: Timestamp,
        expected: Duration,
        reading: ProcessReading,
    ) -> Minute {
        let processes: HashMap<(u32, u64), Seen> = reading
            .processes
            .iter()
            .filter_map(|p| {
                Some((
                    (p.pid, p.created),
                    Seen {
                        program: Program::named(&p.name),
                        cpu: p.cpu?,
                    },
                ))
            })
            .collect();
        let pids: HashMap<u32, (u32, u64)> = processes.keys().map(|k| (k.0, *k)).collect();
        let current = Baseline {
            at: now,
            processes,
            gpu: reading.gpu,
            busy: reading.busy,
        };
        let Some(last) = self.last.replace(current) else {
            return Minute::default();
        };
        let current = self.last.as_ref().expect("set just above");
        let span = now.saturating_duration_since(last.at);
        if span.is_zero() || span > expected * 3 / 2 + Duration::from_secs(5) {
            self.streaks.clear();
            return Minute::default();
        }
        // No program can use more than every core for the whole interval; a delta past that
        // is a counter that jumped, and is dropped.
        let cores = std::thread::available_parallelism().map_or(64, |n| n.get()) as u32;
        let ceiling = span
            .saturating_mul(cores)
            .saturating_add(Duration::from_secs(1));

        let mut work: HashMap<Program, (Duration, Option<Duration>)> = HashMap::new();
        let mut known = Duration::ZERO;
        for (key, seen) in &current.processes {
            let Some(program) = seen.program.clone() else {
                continue;
            };
            let cpu = match last.processes.get(key) {
                Some(before) if seen.cpu >= before.cpu => seen.cpu - before.cpu,
                Some(_) => continue,
                // Started in the interval: all its time is in it.
                None => seen.cpu,
            };
            if cpu > ceiling {
                continue;
            }
            known += cpu;
            work.entry(program).or_default().0 += cpu;
        }
        if let (Some(before), Some(after)) = (&last.gpu, &current.gpu) {
            for (pid, running) in after {
                let Some(key) = pids.get(pid) else { continue };
                let Some(program) = current.processes.get(key).and_then(|s| s.program.clone())
                else {
                    continue;
                };
                let delta = running.saturating_sub(*before.get(pid).unwrap_or(running));
                if delta > span + Duration::from_secs(1) {
                    continue;
                }
                let slot = &mut work.entry(program).or_default().1;
                // Processes of one program use their GPU engines side by side: the program's
                // figure is its busiest process, not a sum that could pass 100%.
                *slot = Some(slot.unwrap_or_default().max(delta));
            }
        }
        let gpu_known = last.gpu.is_some() && current.gpu.is_some();
        if let (Some(before), Some(after)) = (last.busy, current.busy) {
            let rest = after.saturating_sub(before).saturating_sub(known);
            if !rest.is_zero() && rest <= ceiling {
                work.entry(Program::System).or_default().0 += rest;
            }
        }

        let span_ms = ms(span);
        let heavy = self.streaks(&work, span);
        let mut ranked: Vec<(Program, Duration, Option<Duration>)> = work
            .into_iter()
            .map(|(p, (cpu, gpu))| (p, cpu, gpu.or(gpu_known.then_some(Duration::ZERO))))
            .filter(|(_, cpu, gpu)| !cpu.is_zero() || gpu.is_some_and(|g| !g.is_zero()))
            .collect();
        ranked.sort_by(|a, b| {
            (b.1 + b.2.unwrap_or_default())
                .cmp(&(a.1 + a.2.unwrap_or_default()))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut rows = Vec::new();
        let mut others: Option<(Duration, Option<Duration>)> = None;
        for (program, cpu, gpu) in ranked {
            if rows.len() < KEPT_PROGRAMS || program == Program::System {
                rows.push(AppUsage {
                    at,
                    span_ms,
                    program,
                    cpu_ms: ms(cpu),
                    gpu_ms: gpu.map(ms),
                });
            } else {
                let o = others.get_or_insert((Duration::ZERO, gpu.map(|_| Duration::ZERO)));
                o.0 += cpu;
                o.1 = o.1.map(|sum| sum.max(gpu.unwrap_or_default()));
            }
        }
        if let Some((cpu, gpu)) = others {
            rows.push(AppUsage {
                at,
                span_ms,
                program: Program::Others,
                cpu_ms: ms(cpu),
                gpu_ms: gpu.map(ms),
            });
        }
        Minute { rows, heavy }
    }

    fn streaks(
        &mut self,
        work: &HashMap<Program, (Duration, Option<Duration>)>,
        span: Duration,
    ) -> Vec<Heavy> {
        let seconds = span.as_secs_f64();
        let mut heavy = Vec::new();
        let mut streaks = HashMap::new();
        for (program, (cpu, gpu)) in work {
            if !matches!(program, Program::Named(_)) {
                continue;
            }
            let cores = cpu.as_secs_f64() / seconds;
            let gpu = gpu.map(|g| (g.as_secs_f64() / seconds).min(1.0));
            if cores < HEAVY_CORES && gpu.is_none_or(|g| g < HEAVY_GPU) {
                continue;
            }
            let readings = self.streaks.get(program).copied().unwrap_or(0) + 1;
            streaks.insert(program.clone(), readings);
            if readings >= HEAVY_READINGS {
                heavy.push(Heavy {
                    program: program.clone(),
                    readings,
                    cores,
                    gpu,
                });
            }
        }
        // A program not heavy this time starts its streak over.
        self.streaks = streaks;
        heavy.sort_by(|a, b| {
            b.cores
                .total_cmp(&a.cores)
                .then_with(|| a.program.cmp(&b.program))
        });
        heavy
    }
}

fn ms(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use platform::usage::ProcessTimes;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn process(pid: u32, name: &str, cpu_ms: u64) -> ProcessTimes {
        ProcessTimes {
            pid,
            created: u64::from(pid) * 10,
            name: name.into(),
            cpu: Some(Duration::from_millis(cpu_ms)),
        }
    }

    fn reading(processes: Vec<ProcessTimes>, busy_ms: u64) -> ProcessReading {
        ProcessReading {
            processes,
            gpu: None,
            busy: Some(Duration::from_millis(busy_ms)),
        }
    }

    fn named(name: &str) -> Program {
        Program::Named(name.into())
    }

    fn row<'a>(minute: &'a Minute, program: &Program) -> Option<&'a AppUsage> {
        minute.rows.iter().find(|r| &r.program == program)
    }

    #[test]
    fn work_is_the_difference_between_readings_grouped_by_program() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(60_000);
        let first = t.read(
            start,
            at,
            MINUTE,
            reading(
                vec![
                    process(1, "chrome.exe", 1_000),
                    process(2, "chrome.exe", 500),
                ],
                10_000,
            ),
        );
        assert_eq!(
            first,
            Minute::default(),
            "a first reading has nothing to compare"
        );
        let m = t.read(
            start + MINUTE,
            at,
            MINUTE,
            reading(
                vec![
                    process(1, "chrome.exe", 31_000),
                    process(2, "chrome.exe", 10_500),
                    // Started in the minute.
                    process(3, "code.exe", 2_000),
                    // Cannot be opened: no times.
                    ProcessTimes {
                        cpu: None,
                        ..process(4, "csrss.exe", 0)
                    },
                ],
                60_000,
            ),
        );
        let chrome = row(&m, &named("chrome.exe")).unwrap();
        assert_eq!(
            (chrome.cpu_ms, chrome.span_ms, chrome.gpu_ms),
            (40_000, 60_000, None)
        );
        assert_eq!(row(&m, &named("code.exe")).unwrap().cpu_ms, 2_000);
        // 50 s busy in all, 42 s of it readable.
        assert_eq!(row(&m, &Program::System).unwrap().cpu_ms, 8_000);
        assert!(row(&m, &named("csrss.exe")).is_none());
        assert_eq!(m.rows[0].program, named("chrome.exe"));
    }

    #[test]
    fn a_reused_pid_starts_from_zero_and_a_counter_going_back_is_dropped() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(0);
        t.read(
            start,
            at,
            MINUTE,
            reading(
                vec![process(1, "a.exe", 50_000), process(2, "b.exe", 9_000)],
                0,
            ),
        );
        let mut reused = process(1, "c.exe", 3_000);
        reused.created += 1;
        let m = t.read(
            start + MINUTE,
            at,
            MINUTE,
            reading(vec![reused, process(2, "b.exe", 1_000)], 0),
        );
        assert_eq!(row(&m, &named("c.exe")).unwrap().cpu_ms, 3_000);
        assert!(row(&m, &named("a.exe")).is_none());
        assert!(row(&m, &named("b.exe")).is_none());
    }

    #[test]
    fn a_long_gap_gives_nothing_and_starts_over() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(0);
        t.read(start, at, MINUTE, reading(vec![process(1, "a.exe", 0)], 0));
        let slept = t.read(
            start + MINUTE * 10,
            at,
            MINUTE,
            reading(vec![process(1, "a.exe", 9_000)], 9_000),
        );
        assert_eq!(slept, Minute::default());
        let next = t.read(
            start + MINUTE * 11,
            at,
            MINUTE,
            reading(vec![process(1, "a.exe", 10_000)], 10_000),
        );
        assert_eq!(row(&next, &named("a.exe")).unwrap().cpu_ms, 1_000);
    }

    #[test]
    fn beyond_twenty_programs_the_rest_is_one_row() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(0);
        let names: Vec<String> = (0..30).map(|i| format!("p{i:02}.exe")).collect();
        let procs = |scale: u64| {
            names
                .iter()
                .enumerate()
                .map(|(i, n)| process(i as u32 + 1, n, scale * (i as u64 + 1)))
                .collect()
        };
        t.read(start, at, MINUTE, reading(procs(0), 0));
        let m = t.read(start + MINUTE, at, MINUTE, reading(procs(100), 0));
        assert_eq!(m.rows.len(), KEPT_PROGRAMS + 1);
        assert_eq!(m.rows[0].program, named("p29.exe"));
        let others = row(&m, &Program::Others).unwrap();
        // p00..p09: 100 + 200 + ... + 1000.
        assert_eq!(others.cpu_ms, 5_500);
    }

    #[test]
    fn gpu_time_is_the_busiest_process_of_a_program() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(0);
        let with_gpu = |gpu: [(u32, u64); 2]| ProcessReading {
            processes: vec![process(1, "game.exe", 0), process(2, "game.exe", 0)],
            gpu: Some(
                gpu.iter()
                    .map(|&(pid, ms)| (pid, Duration::from_millis(ms)))
                    .collect(),
            ),
            busy: None,
        };
        t.read(start, at, MINUTE, with_gpu([(1, 1_000), (2, 0)]));
        let m = t.read(
            start + MINUTE,
            at,
            MINUTE,
            with_gpu([(1, 31_000), (2, 20_000)]),
        );
        assert_eq!(row(&m, &named("game.exe")).unwrap().gpu_ms, Some(30_000));
    }

    #[test]
    fn a_program_busy_for_five_readings_is_heavy_until_it_calms_down() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(0);
        let mut cpu = 0;
        let mut heavy_at = Vec::new();
        for i in 0..=8u32 {
            // 1.5 cores for six minutes, then idle.
            if (1..=6).contains(&i) {
                cpu += 90_000;
            }
            let m = t.read(
                start + MINUTE * i,
                at,
                MINUTE,
                reading(
                    vec![process(1, "teams.exe", cpu), process(2, "idle.exe", 0)],
                    0,
                ),
            );
            if let Some(h) = m.heavy.first() {
                assert_eq!(h.program, named("teams.exe"));
                assert!((h.cores - 1.5).abs() < 0.01);
                heavy_at.push((i, h.readings));
            }
        }
        assert_eq!(heavy_at, [(5, 5), (6, 6)]);
    }

    #[test]
    fn the_groups_are_never_heavy() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let at = Timestamp::from_unix_ms(0);
        for i in 0..8u32 {
            let m = t.read(
                start + MINUTE * i,
                at,
                MINUTE,
                reading(vec![], u64::from(i) * 120_000),
            );
            assert!(m.heavy.is_empty());
        }
    }
}
