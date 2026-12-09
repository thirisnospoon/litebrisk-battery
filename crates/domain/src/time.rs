use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A wall-clock time, UTC, in milliseconds since the Unix epoch. Stored as is; the local
/// time zone is applied only for display. Wall-clock times can step back when the clock is
/// set, so durations within a run come from the monotonic clock instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(i64);

impl Timestamp {
    pub const fn from_unix_ms(ms: i64) -> Self {
        Self(ms)
    }

    pub const fn unix_ms(self) -> i64 {
        self.0
    }

    /// `None` for times outside what an `i64` of milliseconds holds (about 292 million years
    /// either side of 1970).
    pub fn from_system(time: SystemTime) -> Option<Self> {
        let ms = match time.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_millis()).ok()?,
            Err(before) => i64::try_from(before.duration().as_millis())
                .ok()?
                .checked_neg()?,
        };
        Some(Self(ms))
    }

    /// The time `duration` later, or `None` past the end of the range.
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let ms = i64::try_from(duration.as_millis()).ok()?;
        self.0.checked_add(ms).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_times_convert_on_both_sides_of_the_epoch() {
        let after = UNIX_EPOCH + Duration::from_millis(1_765_000_000_123);
        assert_eq!(
            Timestamp::from_system(after),
            Some(Timestamp::from_unix_ms(1_765_000_000_123))
        );
        let before = UNIX_EPOCH - Duration::from_millis(5);
        assert_eq!(
            Timestamp::from_system(before),
            Some(Timestamp::from_unix_ms(-5))
        );
    }

    #[test]
    fn adding_past_the_range_is_none() {
        let near_end = Timestamp::from_unix_ms(i64::MAX - 1);
        assert_eq!(near_end.checked_add(Duration::from_millis(2)), None);
        assert_eq!(near_end.checked_add(Duration::MAX), None);
        assert_eq!(
            Timestamp::from_unix_ms(1).checked_add(Duration::from_secs(1)),
            Some(Timestamp::from_unix_ms(1_001))
        );
    }
}
