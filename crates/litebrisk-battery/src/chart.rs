//! The charge over the last day, as points for the Overview chart. Worked out apart from
//! drawing so it can be tested.

use std::collections::BTreeMap;
use std::time::Duration;

use store::ChargePoint;

/// The chart covers this much time, in intervals of [`BUCKET`].
pub(crate) const SPAN: Duration = Duration::from_secs(24 * 3600);
pub(crate) const BUCKET: Duration = Duration::from_secs(5 * 60);
/// A gap in the readings longer than this breaks the line: the laptop slept or was off,
/// and a straight line across would claim a charge nobody read.
const MAX_GAP: i64 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    /// Position across the chart, 0 at the start of the span and 1 at its end.
    pub(crate) x: f32,
    /// Charge, 0 to 1.
    pub(crate) charge: f32,
    pub(crate) on_ac: bool,
}

/// Lines of points; a new line starts after a gap.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Chart {
    pub(crate) lines: Vec<Vec<Point>>,
}

impl Chart {
    pub(crate) fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.len() < 2)
    }
}

/// Builds the chart for the span ending at `end_ms`. With several batteries the charge is
/// their energy added up.
pub(crate) fn chart(points: &[ChargePoint], end_ms: i64) -> Chart {
    let bucket = BUCKET.as_millis() as i64;
    let first = (end_ms - SPAN.as_millis() as i64) / bucket;
    let last = end_ms / bucket;
    let mut by_bucket: BTreeMap<i64, (u64, u64, bool)> = BTreeMap::new();
    for p in points {
        if p.bucket < first || p.bucket > last || p.full == 0 {
            continue;
        }
        let entry = by_bucket.entry(p.bucket).or_insert((0, 0, false));
        entry.0 += u64::from(p.remaining.min(p.full));
        entry.1 += u64::from(p.full);
        entry.2 |= p.on_ac;
    }
    let width = (last - first).max(1) as f32;
    let mut chart = Chart::default();
    let mut previous: Option<i64> = None;
    for (k, (remaining, full, on_ac)) in by_bucket {
        let point = Point {
            x: (k - first) as f32 / width,
            charge: remaining as f32 / full as f32,
            on_ac,
        };
        match previous {
            Some(p) if k - p <= MAX_GAP => {
                if let Some(line) = chart.lines.last_mut() {
                    line.push(point);
                }
            }
            _ => chart.lines.push(vec![point]),
        }
        previous = Some(k);
    }
    chart
}

#[cfg(test)]
mod tests {
    use domain::BatteryId;

    use super::*;

    const B: i64 = 5 * 60 * 1000;

    fn point(bucket: i64, remaining: u32, on_ac: bool) -> ChargePoint {
        ChargePoint {
            battery: BatteryId(1),
            bucket,
            remaining,
            full: 1_000,
            on_ac,
        }
    }

    #[test]
    fn no_readings_is_an_empty_chart() {
        assert!(chart(&[], 1_000 * B).is_empty());
    }

    #[test]
    fn readings_become_a_line_across_the_day() {
        let end = 1_000 * B;
        let first = 1_000 - 288;
        let c = chart(
            &[
                point(first, 900, false),
                point(first + 1, 800, false),
                point(1_000, 500, true),
            ],
            end,
        );
        assert_eq!(c.lines.len(), 2, "the long gap breaks the line");
        assert_eq!(c.lines[0][0].x, 0.0);
        assert!((c.lines[0][1].charge - 0.8).abs() < 1e-6);
        assert_eq!(c.lines[1][0].x, 1.0);
        assert!(c.lines[1][0].on_ac);
    }

    #[test]
    fn readings_outside_the_day_are_left_out() {
        let c = chart(&[point(10, 900, false), point(11, 900, false)], 1_000 * B);
        assert!(c.is_empty());
    }

    #[test]
    fn two_batteries_add_up_and_a_charge_above_full_is_full() {
        let mut second = point(999, 1_500, false);
        second.battery = BatteryId(2);
        let c = chart(&[point(999, 500, false), second], 1_000 * B);
        assert!((c.lines[0][0].charge - 0.75).abs() < 1e-6);
    }
}
