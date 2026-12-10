//! Numbers as people read them.

/// Milliwatt-hours as watt-hours, one decimal: "34.8 Wh".
/// A size in bytes, in MB with one decimal (KB below 1 MB).
pub(crate) fn bytes(n: u64) -> String {
    if n < 1_000_000 {
        format!("{} KB", n.div_ceil(1_000))
    } else {
        format!("{:.1} MB", n as f64 / 1e6)
    }
}

pub(crate) fn wh(mwh: u32) -> String {
    format!("{:.1} Wh", f64::from(mwh) / 1000.0)
}

/// Milliwatts as watts, one decimal, without a sign: the words around it say which way.
pub(crate) fn watts(mw: i32) -> String {
    format!("{:.1} W", f64::from(mw.unsigned_abs()) / 1000.0)
}

/// A length of time as "3 h 12 min", "12 min" or "under a minute".
pub(crate) fn duration(ms: u64) -> String {
    let minutes = ms / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "under a minute".to_owned(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// An executable name as people say it: "chrome.exe" is "chrome".
pub(crate) fn program(name: &str) -> &str {
    let lower = name
        .len()
        .checked_sub(4)
        .filter(|&i| name.is_char_boundary(i));
    match lower {
        Some(i) if name[i..].eq_ignore_ascii_case(".exe") && i > 0 => &name[..i],
        _ => name,
    }
}

/// Tenths of a percent, one decimal: "101.9%".
pub(crate) fn permille(p: u32) -> String {
    format!("{}.{}%", p / 10, p % 10)
}

/// A share as a whole percent, rounded, capped at 100: a battery that reports more than its
/// full-charge capacity is full, not at 103%.
pub(crate) fn percent(part: u64, whole: u64) -> Option<u32> {
    if whole == 0 {
        return None;
    }
    let p = (part.saturating_mul(100) + whole / 2) / whole;
    Some(p.min(100) as u32)
}

/// Text that came from hardware, fit to show: control characters dropped, spaces trimmed,
/// at most 48 characters. `None` when nothing is left.
pub(crate) fn device_text(text: Option<&str>) -> Option<String> {
    let clean: String = text?.chars().filter(|c| !c.is_control()).take(48).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

/// `text` with its first letter capitalized, for a message that starts a sentence.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_and_power_read_in_watts() {
        assert_eq!(wh(34_812), "34.8 Wh");
        assert_eq!(wh(0), "0.0 Wh");
        assert_eq!(watts(-7_249), "7.2 W");
        assert_eq!(watts(30_000), "30.0 W");
        assert_eq!(watts(i32::MIN), "2147483.6 W");
        assert_eq!(permille(1_019), "101.9%");
        assert_eq!(permille(968), "96.8%");
    }

    #[test]
    fn percents_round_and_never_pass_100() {
        assert_eq!(percent(34_800, 61_140), Some(57));
        assert_eq!(percent(1, 200), Some(1));
        assert_eq!(percent(63_000, 61_140), Some(100));
        assert_eq!(percent(5, 0), None);
        assert_eq!(percent(u64::MAX, 1), Some(100));
    }

    #[test]
    fn device_text_is_cleaned() {
        assert_eq!(device_text(Some("  BYD\0\n ")), Some("BYD".into()));
        assert_eq!(device_text(Some(" \t")), None);
        assert_eq!(device_text(None), None);
        assert_eq!(
            device_text(Some(&"й".repeat(100))).unwrap().chars().count(),
            48
        );
    }

    #[test]
    fn durations_and_program_names() {
        assert_eq!(duration(0), "under a minute");
        assert_eq!(duration(12 * 60_000 + 5), "12 min");
        assert_eq!(duration(3 * 3_600_000), "3 h");
        assert_eq!(duration(3 * 3_600_000 + 12 * 60_000), "3 h 12 min");
        assert_eq!(program("chrome.exe"), "chrome");
        assert_eq!(program("Code.EXE"), "Code");
        assert_eq!(program(".exe"), ".exe");
        assert_eq!(program("ключ.exe"), "ключ");
        assert_eq!(program("é"), "é");
    }

    #[test]
    fn capitalizes_the_first_letter_only() {
        assert_eq!(sentence("cannot read x"), "Cannot read x");
        assert_eq!(sentence(""), "");
    }
}
