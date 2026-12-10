//! What the window shows, worked out from the collector's snapshot. Kept apart from drawing
//! so it can be tested, and compared: the window redraws only when this changes, not on
//! every reading.

use collector::{BatteryView, HistoryState, Snapshot};
use domain::ChargeState;

use crate::format::{self, device_text};
use crate::text;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) label: &'static str,
    pub(crate) value: String,
    pub(crate) note: Option<&'static str>,
}

fn row(label: &'static str, value: impl Into<String>) -> Row {
    Row {
        label,
        value: value.into(),
        note: None,
    }
}

impl Row {
    fn note(mut self, note: &'static str) -> Self {
        self.note = Some(note);
        self
    }
}

/// Why there is nothing to show yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Empty {
    Reading,
    NoBattery,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Overview {
    pub(crate) percent: Option<u32>,
    pub(crate) charging: bool,
    pub(crate) state: &'static str,
    pub(crate) rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HealthCard {
    pub(crate) title: String,
    /// Full-charge capacity against design, in tenths of a percent, for the bar.
    pub(crate) capacity_permille: Option<u32>,
    pub(crate) health: Option<String>,
    pub(crate) note: &'static str,
    pub(crate) rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Model {
    Empty(Empty),
    Ready {
        overview: Overview,
        health: Vec<HealthCard>,
    },
}

/// A message above the page: the history is not being kept, or the last read failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) message: String,
    pub(crate) hint: &'static str,
}

pub(crate) fn model(snapshot: Option<&Snapshot>) -> Model {
    let Some(snapshot) = snapshot else {
        return Model::Empty(Empty::Reading);
    };
    if snapshot.batteries.is_empty() {
        return Model::Empty(match &snapshot.problem {
            Some(problem) => Empty::Failed(format::sentence(problem)),
            None => Empty::NoBattery,
        });
    }
    Model::Ready {
        overview: overview(snapshot),
        health: snapshot.batteries.iter().map(health_card).collect(),
    }
}

pub(crate) fn notices(snapshot: Option<&Snapshot>) -> Vec<Notice> {
    let Some(snapshot) = snapshot else {
        return Vec::new();
    };
    let mut notices = Vec::new();
    if let (Some(problem), false) = (&snapshot.problem, snapshot.batteries.is_empty()) {
        notices.push(Notice {
            message: format!("{}: {problem}.", text::READ_FAILED),
            hint: text::RETRY_HINT,
        });
    }
    match &snapshot.history {
        HistoryState::Saving => {}
        HistoryState::Unavailable(why) => notices.push(Notice {
            message: format!("{}.", format::sentence(why)),
            hint: text::HISTORY_OFF,
        }),
        HistoryState::Failing(why) => notices.push(Notice {
            message: format!("{}.", format::sentence(why)),
            hint: text::HISTORY_HELD,
        }),
    }
    notices
}

fn overview(snapshot: &Snapshot) -> Overview {
    let batteries = &snapshot.batteries;
    let latest = |b: &BatteryView| b.latest;
    let percent = {
        let pairs: Option<Vec<(u64, u64)>> = batteries
            .iter()
            .map(|b| {
                let s = latest(b);
                Some((u64::from(s.remaining?), u64::from(s.full_charged?)))
            })
            .collect();
        pairs.and_then(|p| {
            let (part, whole) = p.iter().fold((0u64, 0u64), |(a, b), (x, y)| (a + x, b + y));
            format::percent(part, whole)
        })
    };
    let states: Vec<ChargeState> = batteries.iter().map(|b| b.latest.state).collect();
    let state = combined(&states);
    let relative = batteries.iter().any(|b| b.facts.relative);

    let energy = if relative {
        row(text::ENERGY, text::UNKNOWN).note(text::RELATIVE)
    } else {
        let sums = batteries.iter().try_fold((0u32, 0u32), |(r, f), b| {
            Some((
                r.saturating_add(b.latest.remaining?),
                f.saturating_add(b.latest.full_charged?),
            ))
        });
        match sums {
            Some((remaining, full)) => row(
                text::ENERGY,
                text::of(&format::wh(remaining), &format::wh(full)),
            ),
            None => row(text::ENERGY, text::UNKNOWN),
        }
    };

    let rate = if relative {
        None
    } else {
        batteries
            .iter()
            .try_fold(0i32, |sum, b| Some(sum.saturating_add(b.latest.rate?)))
    };
    let power = match rate {
        None => row(text::POWER, text::UNKNOWN),
        Some(mw) => {
            let watts = format::watts(mw);
            let flow = if mw > 0 {
                text::into_battery(&watts)
            } else if mw < 0 {
                text::from_battery(&watts)
            } else {
                watts
            };
            let power = row(text::POWER, flow);
            if state == ChargeState::PluggedNotCharging && mw < 0 {
                power.note(text::HELD)
            } else {
                power
            }
        }
    };

    let yes_no = |v: Option<bool>, yes: &'static str, no: &'static str| match v {
        Some(true) => yes,
        Some(false) => no,
        None => text::UNKNOWN,
    };
    let mut runtime = row(text::RUNTIME, text::NOT_ESTIMATED);
    if snapshot.history == HistoryState::Saving {
        runtime = runtime.note(text::NO_FORECAST);
    }
    Overview {
        percent,
        charging: state == ChargeState::Charging,
        state: match state {
            ChargeState::Charging => text::CHARGING,
            ChargeState::Discharging => text::ON_BATTERY,
            ChargeState::PluggedNotCharging => text::PLUGGED,
            ChargeState::Full => text::FULL,
            ChargeState::Unknown => text::STATE_UNKNOWN,
        },
        rows: vec![
            energy,
            power,
            runtime,
            row(
                text::SOURCE,
                yes_no(snapshot.on_ac, text::AC, text::BATTERY),
            ),
        ],
    }
}

/// The state of the whole computer when it has more than one battery: one charging means
/// charging, all full means full.
fn combined(states: &[ChargeState]) -> ChargeState {
    use ChargeState::*;
    if states.contains(&Charging) {
        Charging
    } else if !states.is_empty() && states.iter().all(|s| *s == Full) {
        Full
    } else if states.contains(&Discharging) {
        Discharging
    } else if states.contains(&PluggedNotCharging) || states.contains(&Full) {
        PluggedNotCharging
    } else {
        Unknown
    }
}

fn health_card(battery: &BatteryView) -> HealthCard {
    let facts = &battery.facts;
    let sample = &battery.latest;
    let capacity = |mwh: Option<u32>| match (facts.relative, mwh) {
        (false, Some(mwh)) if mwh > 0 => format::wh(mwh),
        (true, _) => text::UNKNOWN.to_owned(),
        _ => text::NOT_REPORTED.to_owned(),
    };
    let (health, note) = match battery.health {
        // A battery cannot be healthier than new: a reading above design is within the
        // gauge's error, so it shows as 100% with a note.
        Some(h) if h.above_design() => (Some("100%".to_owned()), text::ABOVE_DESIGN),
        Some(h) => (Some(format::permille(h.permille())), ""),
        None if facts.relative => (None, text::HEALTH_RELATIVE),
        None => (None, text::HEALTH_MISSING),
    };
    let mut rows = Vec::new();
    if let Some(wear) = battery.health.and_then(|h| h.wear_permille()) {
        rows.push(Row {
            label: text::HEALTH_ROW,
            value: text::wear(&format::permille(wear)),
            note: None,
        });
    }
    rows.extend([
        row(text::DESIGN, capacity(facts.designed_capacity)),
        row(text::FULL_CHARGE, capacity(sample.full_charged)),
        row(
            text::CYCLES,
            sample
                .cycle_count
                .filter(|&c| c > 0)
                .map_or_else(|| text::NOT_REPORTED.to_owned(), |c| c.to_string()),
        ),
        row(
            text::CHEMISTRY,
            device_text(facts.chemistry.as_deref()).map_or_else(
                || text::NOT_REPORTED.to_owned(),
                |c| text::chemistry(&c).to_owned(),
            ),
        ),
        row(
            text::MANUFACTURER,
            device_text(facts.manufacturer.as_deref())
                .unwrap_or_else(|| text::NOT_REPORTED.to_owned()),
        ),
    ]);
    HealthCard {
        title: device_text(facts.device_name.as_deref())
            .unwrap_or_else(|| text::BATTERY.to_owned()),
        capacity_permille: battery.health.map(|h| h.permille().min(1_000)),
        health,
        note,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use domain::{BatteryFacts, BatteryId, Health, Sample, Timestamp, Trigger};

    use super::*;

    fn battery(state: ChargeState, remaining: u32, rate: i32) -> BatteryView {
        let facts = BatteryFacts {
            manufacturer: Some("BYD".into()),
            device_name: Some("L22B4PE0".into()),
            chemistry: Some("LiP".into()),
            relative: false,
            designed_capacity: Some(60_000),
        };
        BatteryView {
            id: Some(BatteryId(1)),
            health: Health::from_capacities(facts.designed_capacity, Some(61_140), false),
            facts,
            latest: Sample {
                at: Timestamp::from_unix_ms(0),
                trigger: Trigger::Poll,
                power_online: state != ChargeState::Discharging,
                state,
                remaining: Some(remaining),
                full_charged: Some(61_140),
                rate: Some(rate),
                voltage_mv: Some(12_000),
                cycle_count: Some(215),
            },
        }
    }

    fn snapshot(batteries: Vec<BatteryView>) -> Snapshot {
        Snapshot {
            batteries,
            on_ac: Some(false),
            battery_saver: Some(false),
            history: HistoryState::Saving,
            problem: None,
            heavy: Vec::new(),
        }
    }

    fn value(rows: &[Row], label: &str) -> String {
        rows.iter()
            .find(|r| r.label == label)
            .unwrap()
            .value
            .clone()
    }

    #[test]
    fn before_the_first_reading_and_without_a_battery() {
        assert_eq!(model(None), Model::Empty(Empty::Reading));
        assert_eq!(
            model(Some(&snapshot(vec![]))),
            Model::Empty(Empty::NoBattery)
        );
        let mut failed = snapshot(vec![]);
        failed.problem = Some("access is denied".into());
        assert_eq!(
            model(Some(&failed)),
            Model::Empty(Empty::Failed("Access is denied".into()))
        );
        assert!(notices(Some(&failed)).is_empty());
    }

    #[test]
    fn a_discharging_battery_reads_in_words_and_watts() {
        let Model::Ready { overview, health } = model(Some(&snapshot(vec![battery(
            ChargeState::Discharging,
            34_800,
            -7_249,
        )]))) else {
            panic!("no battery shown");
        };
        assert_eq!(overview.percent, Some(57));
        assert_eq!(overview.state, "On battery");
        assert_eq!(value(&overview.rows, text::ENERGY), "34.8 Wh of 61.1 Wh");
        assert_eq!(value(&overview.rows, text::POWER), "7.2 W from the battery");
        assert_eq!(value(&overview.rows, text::SOURCE), "Battery");
        assert_eq!(health.len(), 1);
        assert_eq!(health[0].title, "L22B4PE0");
        assert_eq!(health[0].health.as_deref(), Some("100%"));
        assert_eq!(health[0].capacity_permille, Some(1_000));
        assert_eq!(health[0].note, text::ABOVE_DESIGN);
        assert_eq!(value(&health[0].rows, text::CHEMISTRY), "Lithium polymer");
        assert_eq!(value(&health[0].rows, text::CYCLES), "215");
    }

    #[test]
    fn a_held_battery_explains_its_small_drain() {
        let Model::Ready { overview, .. } = model(Some(&snapshot(vec![battery(
            ChargeState::PluggedNotCharging,
            34_800,
            -450,
        )]))) else {
            panic!("no battery shown");
        };
        let power = overview
            .rows
            .iter()
            .find(|r| r.label == text::POWER)
            .unwrap();
        assert_eq!(power.note, Some(text::HELD));
        assert_eq!(overview.state, text::PLUGGED);
    }

    #[test]
    fn unknowns_stay_unknown() {
        let mut b = battery(ChargeState::Unknown, 0, 0);
        b.latest.remaining = None;
        b.latest.rate = None;
        b.latest.cycle_count = Some(0);
        b.facts.chemistry = Some("\0 ".into());
        b.health = None;
        let mut s = snapshot(vec![b]);
        s.on_ac = None;
        s.battery_saver = None;
        let Model::Ready { overview, health } = model(Some(&s)) else {
            panic!("no battery shown");
        };
        assert_eq!(overview.percent, None);
        assert_eq!(value(&overview.rows, text::ENERGY), text::UNKNOWN);
        assert_eq!(value(&overview.rows, text::POWER), text::UNKNOWN);
        assert_eq!(value(&overview.rows, text::SOURCE), text::UNKNOWN);
        assert_eq!(health[0].health, None);
        assert_eq!(health[0].note, text::HEALTH_MISSING);
        assert_eq!(value(&health[0].rows, text::CYCLES), text::NOT_REPORTED);
        assert_eq!(value(&health[0].rows, text::CHEMISTRY), text::NOT_REPORTED);
    }

    #[test]
    fn relative_units_show_no_watt_hours() {
        let mut b = battery(ChargeState::Discharging, 57, -3);
        b.facts.relative = true;
        b.latest.full_charged = Some(100);
        b.health = None;
        let Model::Ready { overview, health } = model(Some(&snapshot(vec![b]))) else {
            panic!("no battery shown");
        };
        assert_eq!(overview.percent, Some(57));
        assert_eq!(value(&overview.rows, text::ENERGY), text::UNKNOWN);
        assert_eq!(value(&overview.rows, text::POWER), text::UNKNOWN);
        assert_eq!(value(&health[0].rows, text::DESIGN), text::UNKNOWN);
        assert_eq!(health[0].note, text::HEALTH_RELATIVE);
    }

    #[test]
    fn two_batteries_add_up() {
        let a = battery(ChargeState::Discharging, 30_000, -5_000);
        let b = battery(ChargeState::Full, 61_140, 0);
        let Model::Ready { overview, health } = model(Some(&snapshot(vec![a, b]))) else {
            panic!("no battery shown");
        };
        assert_eq!(overview.percent, Some(75));
        assert_eq!(overview.state, text::ON_BATTERY);
        assert_eq!(value(&overview.rows, text::ENERGY), "91.1 Wh of 122.3 Wh");
        assert_eq!(health.len(), 2);
        assert_eq!(
            combined(&[ChargeState::Full, ChargeState::Full]),
            ChargeState::Full
        );
        assert_eq!(combined(&[]), ChargeState::Unknown);
    }

    #[test]
    fn readings_that_differ_only_in_time_compare_equal() {
        let a = battery(ChargeState::Discharging, 34_800, -7_249);
        let mut b = a.clone();
        b.latest.at = Timestamp::from_unix_ms(2_000);
        b.latest.trigger = Trigger::Wait;
        assert_eq!(
            model(Some(&snapshot(vec![a]))),
            model(Some(&snapshot(vec![b])))
        );
    }

    #[test]
    fn history_problems_become_notices() {
        let mut s = snapshot(vec![battery(ChargeState::Discharging, 1, -1)]);
        assert!(notices(Some(&s)).is_empty());
        s.history = HistoryState::Failing("the history could not be saved: disk full".into());
        let n = notices(Some(&s));
        assert_eq!(n[0].message, "The history could not be saved: disk full.");
        assert_eq!(n[0].hint, text::HISTORY_HELD);
        s.history = HistoryState::Unavailable("x is damaged".into());
        s.problem = Some("the device is gone".into());
        let n = notices(Some(&s));
        assert_eq!(n.len(), 2);
        assert_eq!(n[1].hint, text::HISTORY_OFF);
        let Model::Ready { overview, .. } = model(Some(&s)) else {
            panic!("no battery shown");
        };
        let runtime = overview
            .rows
            .iter()
            .find(|r| r.label == text::RUNTIME)
            .unwrap();
        assert_eq!(runtime.note, None, "promises a history that is not kept");
    }
}
