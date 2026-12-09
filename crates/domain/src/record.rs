use crate::{ChargeState, Timestamp};

/// A battery's row in the history. Assigned by the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BatteryId(pub i64);

/// What a battery says about itself that does not change while it is in the laptop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryFacts {
    pub manufacturer: Option<String>,
    pub device_name: Option<String>,
    pub chemistry: Option<String>,
    /// Capacities and rates are in the battery's own relative units, not mWh and mW.
    pub relative: bool,
    pub designed_capacity: Option<u32>,
}

/// What caused a reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// The first reading after the app started or a battery appeared.
    Start,
    /// A driver wait returned: the capacity left its band, the power state changed or the
    /// wait timed out.
    Wait,
    /// The window is visible and the collector polled.
    Poll,
    /// The first reading after the system resumed.
    Resume,
    /// A power notification arrived: AC plugged or unplugged, battery saver.
    PowerChange,
}

/// One reading of one battery. `None` means the driver did not report the value; nothing is
/// filled in. Capacities and rates are mWh and mW, or relative units when the battery's
/// [`BatteryFacts::relative`] is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub at: Timestamp,
    pub trigger: Trigger,
    pub power_online: bool,
    pub state: ChargeState,
    pub remaining: Option<u32>,
    pub full_charged: Option<u32>,
    /// Net flow into the battery: positive while charging, negative while discharging.
    pub rate: Option<i32>,
    pub voltage_mv: Option<u32>,
    pub cycle_count: Option<u32>,
}

impl Sample {
    /// The power source or charge state differs: a reading the history must keep even when
    /// readings are being thinned out.
    pub fn changes_state_from(&self, earlier: &Sample) -> bool {
        self.power_online != earlier.power_online || self.state != earlier.state
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// The app started collecting. A start with no stop before it means the app or the
    /// system ended without warning; history does not bridge that gap.
    Started,
    /// The app stopped collecting cleanly.
    Stopped,
    Suspend,
    Resume,
    OnAc,
    OnBattery,
    SaverOn,
    SaverOff,
    BatteryAdded,
    BatteryRemoved,
    /// The active power scheme changed; the detail is the scheme GUID.
    SchemeChanged,
    /// Readings were dropped because the database could not take them; the history has a
    /// gap up to this event.
    SamplesDropped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub at: Timestamp,
    pub kind: EventKind,
    pub battery: Option<BatteryId>,
    /// A short machine-readable value, such as a scheme GUID. Never user content.
    pub detail: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(power_online: bool, state: ChargeState, remaining: u32) -> Sample {
        Sample {
            at: Timestamp::from_unix_ms(0),
            trigger: Trigger::Poll,
            power_online,
            state,
            remaining: Some(remaining),
            full_charged: Some(61_140),
            rate: Some(-1_000),
            voltage_mv: Some(12_000),
            cycle_count: Some(215),
        }
    }

    #[test]
    fn only_power_and_charge_state_count_as_changes() {
        let a = sample(false, ChargeState::Discharging, 50_000);
        assert!(!sample(false, ChargeState::Discharging, 40_000).changes_state_from(&a));
        assert!(sample(true, ChargeState::Discharging, 50_000).changes_state_from(&a));
        assert!(sample(false, ChargeState::Unknown, 50_000).changes_state_from(&a));
    }
}
