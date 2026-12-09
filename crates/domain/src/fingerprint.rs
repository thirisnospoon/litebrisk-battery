use std::fmt;

use crate::BatteryFacts;

/// Identifies a physical battery across reinsertions and restarts without storing its serial
/// number (docs/adr/0003-storage.md). Not a secret: a serial number has few enough values to
/// be found from its hash, so the fingerprint stays in the data folder.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(u64);

const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;

impl Fingerprint {
    /// FNV-1a over the facts, the serial number and the unique id. Each field is preceded by
    /// a presence byte and followed by a separator, so a missing field and an empty one, or a
    /// value that moved from one field to the next, hash differently.
    pub fn of(facts: &BatteryFacts, serial_number: Option<&str>, unique_id: Option<&str>) -> Self {
        let designed = facts.designed_capacity.map(|c| c.to_string());
        let fields = [
            facts.manufacturer.as_deref(),
            facts.device_name.as_deref(),
            facts.chemistry.as_deref(),
            designed.as_deref(),
            serial_number,
            unique_id,
        ];
        let mut hash = OFFSET_BASIS;
        let mut feed = |byte: u8| {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(PRIME);
        };
        for field in fields {
            match field {
                Some(text) => {
                    feed(1);
                    text.bytes().for_each(&mut feed);
                }
                None => feed(0),
            }
            feed(0x1f);
        }
        Self(hash)
    }

    /// Sixteen lowercase hex digits.
    pub fn to_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != 16 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u64::from_str_radix(text, 16).ok().map(Self)
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> BatteryFacts {
        BatteryFacts {
            manufacturer: Some("BYD".into()),
            device_name: Some("L22B3PG1".into()),
            chemistry: Some("LiP".into()),
            relative: false,
            designed_capacity: Some(60_000),
        }
    }

    #[test]
    fn the_same_battery_gives_the_same_fingerprint() {
        let a = Fingerprint::of(&facts(), Some("1234"), Some("BYD1234"));
        let b = Fingerprint::of(&facts(), Some("1234"), Some("BYD1234"));
        assert_eq!(a, b);
    }

    #[test]
    fn any_field_changes_it() {
        let base = Fingerprint::of(&facts(), Some("1234"), Some("u"));
        assert_ne!(base, Fingerprint::of(&facts(), Some("1235"), Some("u")));
        assert_ne!(base, Fingerprint::of(&facts(), Some("1234"), None));
        let mut other = facts();
        other.designed_capacity = Some(60_001);
        assert_ne!(base, Fingerprint::of(&other, Some("1234"), Some("u")));
    }

    #[test]
    fn missing_empty_and_shifted_fields_differ() {
        let empty = Fingerprint::of(&facts(), Some(""), None);
        let missing = Fingerprint::of(&facts(), None, None);
        assert_ne!(empty, missing);
        let shifted = Fingerprint::of(&facts(), Some("ab"), Some("c"));
        let unshifted = Fingerprint::of(&facts(), Some("a"), Some("bc"));
        assert_ne!(shifted, unshifted);
    }

    #[test]
    fn it_is_stable_across_releases() {
        // A changed hash would split every user's history into two batteries.
        let empty = BatteryFacts {
            manufacturer: None,
            device_name: None,
            chemistry: None,
            relative: false,
            designed_capacity: None,
        };
        assert_eq!(
            Fingerprint::of(&empty, None, None).to_hex(),
            "7ee8b685a8dc0f7d"
        );
        let byd = BatteryFacts {
            manufacturer: Some("BYD".into()),
            ..empty
        };
        assert_eq!(
            Fingerprint::of(&byd, None, None).to_hex(),
            "b96613f110cf08c5"
        );
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        let fp = Fingerprint::of(&facts(), Some("1"), None);
        assert_eq!(Fingerprint::from_hex(&fp.to_hex()), Some(fp));
        for junk in [
            "",
            "abc",
            "zzzzzzzzzzzzzzzz",
            "+123456789abcdef",
            "0123456789abcdef0",
        ] {
            assert_eq!(Fingerprint::from_hex(junk), None, "{junk}");
        }
    }
}
