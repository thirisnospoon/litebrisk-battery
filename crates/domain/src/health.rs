/// Full-charge capacity as a share of the designed capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Health {
    permille: u32,
}

/// Above this the reading is more likely a wrong designed capacity than a battery that
/// holds half as much again as it was built for; health is then unknown.
const PLAUSIBLE_MAX_PERMILLE: u32 = 1_500;

impl Health {
    /// Health from the battery's own capacities. Unknown when either is missing or zero,
    /// when the battery reports relative units (their ratio says nothing about wear), and
    /// when the ratio is implausible.
    pub fn from_capacities(
        designed: Option<u32>,
        full_charged: Option<u32>,
        relative: bool,
    ) -> Option<Self> {
        if relative {
            return None;
        }
        let (designed, full) = (
            designed.filter(|&d| d > 0)?,
            full_charged.filter(|&f| f > 0)?,
        );
        let permille = (u64::from(full) * 1_000 + u64::from(designed) / 2) / u64::from(designed);
        u32::try_from(permille)
            .ok()
            .filter(|&p| p <= PLAUSIBLE_MAX_PERMILLE)
            .map(|permille| Self { permille })
    }

    /// Tenths of a percent: 1019 is 101.9%.
    pub fn permille(self) -> u32 {
        self.permille
    }

    /// The battery holds more than it was designed to. Controllers measure capacity within a
    /// few percent, so this is tolerance, not negative wear.
    pub fn above_design(self) -> bool {
        self.permille > 1_000
    }

    /// Wear in tenths of a percent, or `None` when the battery holds at least its design.
    pub fn wear_permille(self) -> Option<u32> {
        (self.permille < 1_000).then(|| 1_000 - self.permille)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_laptop_is_above_design() {
        let health = Health::from_capacities(Some(60_000), Some(61_140), false).unwrap();
        assert_eq!(health.permille(), 1_019);
        assert!(health.above_design());
        assert_eq!(health.wear_permille(), None);
    }

    #[test]
    fn a_worn_battery_reports_wear() {
        let health = Health::from_capacities(Some(50_000), Some(41_234), false).unwrap();
        assert_eq!(health.permille(), 825);
        assert_eq!(health.wear_permille(), Some(175));
        assert!(!health.above_design());
    }

    #[test]
    fn exactly_design_is_neither_worn_nor_above() {
        let health = Health::from_capacities(Some(100), Some(100), false).unwrap();
        assert_eq!(health.wear_permille(), None);
        assert!(!health.above_design());
    }

    #[test]
    fn unknown_inputs_give_unknown_health() {
        assert_eq!(Health::from_capacities(None, Some(1), false), None);
        assert_eq!(Health::from_capacities(Some(1), None, false), None);
        assert_eq!(Health::from_capacities(Some(0), Some(1), false), None);
        assert_eq!(Health::from_capacities(Some(1), Some(0), false), None);
        assert_eq!(Health::from_capacities(Some(100), Some(90), true), None);
    }

    #[test]
    fn implausible_ratios_are_unknown_and_nothing_overflows() {
        assert_eq!(
            Health::from_capacities(Some(1), Some(u32::MAX), false),
            None
        );
        assert_eq!(
            Health::from_capacities(Some(1_000), Some(1_501), false),
            None
        );
        assert!(Health::from_capacities(Some(1_000), Some(1_500), false).is_some());
        assert_eq!(
            Health::from_capacities(Some(u32::MAX), Some(1), false).map(Health::permille),
            Some(0)
        );
    }
}
