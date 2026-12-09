/// What a battery is doing, as the user would describe it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChargeState {
    Charging,
    Discharging,
    /// On AC and not charging, below full. Controllers do this near full or to protect the
    /// battery, and often report a small discharge meanwhile: that rate is the battery's, not
    /// the laptop's draw from the wall.
    PluggedNotCharging,
    /// On AC, not charging, at or above its full-charge capacity.
    Full,
    Unknown,
}

impl ChargeState {
    /// Classifies a reading from the driver's flags and capacities.
    ///
    /// The power flag decides before the discharge flag: on AC, a driver that says
    /// "discharging" while the charger holds the battery is plugged in, not running on it.
    pub fn classify(
        power_online: bool,
        charging: bool,
        discharging: bool,
        remaining: Option<u32>,
        full_charged: Option<u32>,
    ) -> Self {
        if charging {
            return Self::Charging;
        }
        if power_online {
            return match (remaining, full_charged) {
                (Some(remaining), Some(full)) if full > 0 && remaining >= full => Self::Full,
                _ => Self::PluggedNotCharging,
            };
        }
        if discharging {
            Self::Discharging
        } else {
            Self::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ChargeState::{self, *};

    #[test]
    fn charging_wins_whatever_else_is_set() {
        assert_eq!(
            ChargeState::classify(true, true, true, None, None),
            Charging
        );
        assert_eq!(
            ChargeState::classify(false, true, false, None, None),
            Charging
        );
    }

    #[test]
    fn plugged_in_and_discharging_is_plugged_not_charging() {
        // The reference laptop at 98% on AC: online, discharging at 0.6-2.8 W.
        let state = ChargeState::classify(true, false, true, Some(59_900), Some(61_140));
        assert_eq!(state, PluggedNotCharging);
    }

    #[test]
    fn plugged_in_at_full_capacity_is_full() {
        assert_eq!(
            ChargeState::classify(true, false, false, Some(61_140), Some(61_140)),
            Full
        );
        assert_eq!(
            ChargeState::classify(true, false, false, Some(61_200), Some(61_140)),
            Full
        );
    }

    #[test]
    fn unknown_capacities_on_ac_are_not_called_full() {
        for (remaining, full) in [(None, Some(1)), (Some(1), None), (Some(0), Some(0))] {
            assert_eq!(
                ChargeState::classify(true, false, false, remaining, full),
                PluggedNotCharging
            );
        }
    }

    #[test]
    fn off_ac() {
        assert_eq!(
            ChargeState::classify(false, false, true, Some(1), Some(2)),
            Discharging
        );
        assert_eq!(
            ChargeState::classify(false, false, false, None, None),
            Unknown
        );
    }
}
