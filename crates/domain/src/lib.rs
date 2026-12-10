//! Battery readings and the rules for reading them. No I/O: the types here are filled by the
//! collector from the platform crate and stored by the store crate.

mod charge;
mod fingerprint;
mod health;
mod record;
mod time;
mod usage;

pub use charge::ChargeState;
pub use fingerprint::Fingerprint;
pub use health::Health;
pub use record::{BatteryFacts, BatteryId, Event, EventKind, Sample, Trigger};
pub use time::Timestamp;
pub use usage::{AppTotal, AppUsage, MAX_PROGRAM, Program};
