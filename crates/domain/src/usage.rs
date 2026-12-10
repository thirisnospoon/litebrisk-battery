//! Programs' processor and graphics time on battery (docs/adr/0004-app-usage.md).

use crate::Timestamp;

/// Longest program name kept; longer ones are cut.
pub const MAX_PROGRAM: usize = 64;

/// Who used the time: a program by its executable name, or one of two groups.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Program {
    /// An executable file name such as `chrome.exe`, as the system lists it.
    Named(String),
    /// Programs outside the ones kept for a minute.
    Others,
    /// Processes that cannot be read without administrator rights, and the kernel: what
    /// remains of the busy time after every readable process.
    System,
}

impl Program {
    /// A program from a name the system reported: control characters removed, cut to
    /// [`MAX_PROGRAM`] characters. `None` when nothing is left.
    pub fn named(name: &str) -> Option<Self> {
        let clean: String = name
            .chars()
            .filter(|c| !c.is_control() && *c != '*')
            .take(MAX_PROGRAM)
            .collect();
        let clean = clean.trim();
        (!clean.is_empty()).then(|| Self::Named(clean.to_owned()))
    }

    /// The text stored for it. `*` cannot be part of a Windows file name, so the groups
    /// cannot collide with a program.
    pub fn key(&self) -> &str {
        match self {
            Self::Named(name) => name,
            Self::Others => "*others",
            Self::System => "*system",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "*others" => Some(Self::Others),
            "*system" => Some(Self::System),
            _ if key.starts_with('*') => None,
            _ => Self::named(key),
        }
    }
}

/// One program's work during one reading interval on battery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppUsage {
    /// The end of the interval.
    pub at: Timestamp,
    pub span_ms: u32,
    pub program: Program,
    /// Processor time over all cores: 2 cores busy for a minute is 120,000.
    pub cpu_ms: u32,
    /// Running time of the program's busiest GPU engine; `None` when unknown.
    pub gpu_ms: Option<u32>,
}

/// A program's work added up over a period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppTotal {
    pub program: Program,
    pub cpu_ms: u64,
    pub gpu_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned_and_groups_round_trip() {
        assert_eq!(
            Program::named(" chrome.exe\0 "),
            Some(Program::Named("chrome.exe".into()))
        );
        assert_eq!(Program::named("\n"), None);
        assert_eq!(
            Program::named("*system"),
            Some(Program::Named("system".into()))
        );
        let long = Program::named(&"é".repeat(200)).unwrap();
        assert_eq!(long.key().chars().count(), MAX_PROGRAM);
        for p in [
            Program::Others,
            Program::System,
            Program::Named("a.exe".into()),
        ] {
            assert_eq!(Program::from_key(p.key()), Some(p));
        }
        assert_eq!(Program::from_key("*nope"), None);
    }
}
