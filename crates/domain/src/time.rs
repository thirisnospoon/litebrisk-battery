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

    /// The time as RFC 3339 in UTC to the second, `2026-12-10T08:30:05Z`, for logs and
    /// exports. Times before year 0 or after 9999 are written with more digits as they come.
    pub fn utc_text(self) -> String {
        let secs = self.0.div_euclid(1_000);
        let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        let (year, month, day) = civil_from_days(days);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            rest / 3_600,
            rest % 3_600 / 60,
            rest % 60
        )
    }

    /// The time `duration` later, or `None` past the end of the range.
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let ms = i64::try_from(duration.as_millis()).ok()?;
        self.0.checked_add(ms).map(Self)
    }
}

/// The proleptic Gregorian date of a day counted from 1970-01-01, after Howard Hinnant's
/// `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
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

    #[test]
    fn utc_text_is_rfc_3339() {
        assert_eq!(
            Timestamp::from_unix_ms(0).utc_text(),
            "1970-01-01T00:00:00Z"
        );
        assert_eq!(
            Timestamp::from_unix_ms(1_765_355_405_999).utc_text(),
            "2025-12-10T08:30:05Z"
        );
        // A leap day, and the last second before a new year.
        assert_eq!(
            Timestamp::from_unix_ms(951_782_400_000).utc_text(),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(
            Timestamp::from_unix_ms(1_798_761_599_000).utc_text(),
            "2026-12-31T23:59:59Z"
        );
        assert_eq!(
            Timestamp::from_unix_ms(-1).utc_text(),
            "1969-12-31T23:59:59Z"
        );
        // The ends of the range do not overflow.
        let _ = Timestamp::from_unix_ms(i64::MIN).utc_text();
        let _ = Timestamp::from_unix_ms(i64::MAX).utc_text();
    }
}
