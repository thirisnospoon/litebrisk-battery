//! The programs list in History: which programs did the work while the laptop ran on
//! battery (docs/adr/0004-app-usage.md). Built from the database's totals, apart from drawing.

use std::time::Duration;

use collector::Heavy;
use domain::{AppTotal, Program};

use crate::{format, text};

/// Rows asked of the database; the list shows the programs that matter, not all of them.
pub(crate) const LISTED: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Period {
    #[default]
    Day,
    Week,
    Month,
}

impl Period {
    pub(crate) const ALL: [Self; 3] = [Self::Day, Self::Week, Self::Month];

    pub(crate) fn length(self) -> Duration {
        const DAY: u64 = 24 * 3600;
        Duration::from_secs(match self {
            Self::Day => DAY,
            Self::Week => 7 * DAY,
            Self::Month => 30 * DAY,
        })
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Day => text::DAY,
            Self::Week => text::WEEK,
            Self::Month => text::MONTH,
        }
    }
}

/// What the database gave for a period.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Recorded {
    pub(crate) totals: Vec<AppTotal>,
    /// Time on battery the totals cover.
    pub(crate) span_ms: u64,
    /// Energy the batteries gave over the period, in mWh.
    pub(crate) used_mwh: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AppRow {
    pub(crate) program: Program,
    pub(crate) name: String,
    /// Share of all the work recorded, in tenths of a percent.
    pub(crate) permille: u32,
    pub(crate) detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BusyRow {
    pub(crate) program: Program,
    pub(crate) line: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Apps {
    /// Not asked yet, or the answer has not come.
    Loading,
    /// The history is not kept, so there is nothing to add up.
    NoHistory,
    Failed(String),
    Ready {
        summary: Option<String>,
        rows: Vec<AppRow>,
    },
}

pub(crate) fn apps(recorded: &Recorded) -> Apps {
    let work = |t: &AppTotal| t.cpu_ms.saturating_add(t.gpu_ms);
    let all: u64 = recorded.totals.iter().map(work).sum();
    if all == 0 || recorded.span_ms == 0 {
        return Apps::Ready {
            summary: None,
            rows: Vec::new(),
        };
    }
    let used = (recorded.used_mwh > 0)
        .then(|| format::wh(u32::try_from(recorded.used_mwh).unwrap_or(u32::MAX)));
    let summary = text::apps_summary(&format::duration(recorded.span_ms), used.as_deref());
    let span = recorded.span_ms as f64;
    let rows = recorded
        .totals
        .iter()
        .filter(|t| work(t) > 0)
        .map(|t| {
            let permille = u32::try_from(work(t).saturating_mul(1_000) / all).unwrap_or(1_000);
            let mut detail = text::cores(t.cpu_ms as f64 / span);
            let gpu = t.gpu_ms as f64 / span;
            if gpu >= 0.005 {
                detail = format!("{detail}, {}", text::gpu(gpu.min(1.0)));
            }
            AppRow {
                program: t.program.clone(),
                name: name(&t.program).to_owned(),
                permille,
                detail,
            }
        })
        .collect();
    Apps::Ready {
        summary: Some(summary),
        rows,
    }
}

pub(crate) fn busy(heavy: &[Heavy]) -> Vec<BusyRow> {
    heavy
        .iter()
        .map(|h| BusyRow {
            program: h.program.clone(),
            line: text::busy(name(&h.program), h.readings, h.cores),
        })
        .collect()
}

pub(crate) fn name(program: &Program) -> &str {
    match program {
        Program::Named(name) => format::program(name),
        Program::Others => text::OTHER_PROGRAMS,
        Program::System => text::SYSTEM_PROGRAMS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(program: Program, cpu_ms: u64, gpu_ms: u64) -> AppTotal {
        AppTotal {
            program,
            cpu_ms,
            gpu_ms,
        }
    }

    #[test]
    fn nothing_recorded_is_an_empty_list() {
        assert_eq!(
            apps(&Recorded::default()),
            Apps::Ready {
                summary: None,
                rows: Vec::new()
            }
        );
    }

    #[test]
    fn shares_add_the_processor_and_graphics_work() {
        let hour = 3_600_000;
        let Apps::Ready { summary, rows } = apps(&Recorded {
            totals: vec![
                total(Program::Named("chrome.exe".into()), hour, hour / 2),
                total(Program::System, hour / 2, 0),
                total(Program::Named("idle.exe".into()), 0, 0),
            ],
            span_ms: 2 * hour,
            used_mwh: 12_400,
        }) else {
            panic!("not ready");
        };
        assert_eq!(summary.as_deref(), Some("2 h on battery, 12.4 Wh used."));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "chrome");
        assert_eq!(rows[0].permille, 750);
        assert_eq!(rows[0].detail, "0.5 cores, GPU 25%");
        assert_eq!(rows[1].name, text::SYSTEM_PROGRAMS);
        assert_eq!(rows[1].detail, "0.2 cores");
    }

    #[test]
    fn a_busy_program_is_named_plainly() {
        let rows = busy(&[Heavy {
            program: Program::Named("ms-teams.exe".into()),
            readings: 7,
            cores: 1.1,
            gpu: None,
        }]);
        assert_eq!(
            rows[0].line,
            "ms-teams has kept a processor core busy for 7 minutes."
        );
    }
}
