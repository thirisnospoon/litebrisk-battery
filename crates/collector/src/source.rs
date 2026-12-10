//! Where readings come from and where they go, as traits, so the collector can be tested with
//! fake batteries and a fake history.

use std::io;
use std::sync::Arc;

use domain::{BatteryFacts, Fingerprint, Timestamp};
use platform::battery::{Information, Status, Wait};
use platform::notify::PowerEvent;
use store::{Batch, DbError, Registered};

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("the battery was removed or replaced")]
    Gone,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// A battery and what identifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub facts: BatteryFacts,
    pub fingerprint: Fingerprint,
}

pub type PowerHandler = Box<dyn Fn(PowerEvent) + Send + Sync>;

/// The batteries and power notifications of the machine.
pub trait Provider: Send + 'static {
    /// The system batteries present now.
    fn batteries(&mut self) -> io::Result<Vec<Box<dyn Device>>>;

    /// Calls `handler` on power changes until the returned value is dropped. The current
    /// values may be delivered at once.
    fn subscribe(&mut self, handler: PowerHandler) -> io::Result<Box<dyn Send>>;

    /// What reads every process's times, when the machine offers it.
    fn processes(&mut self) -> Option<Box<dyn Processes>> {
        None
    }
}

/// Every process's processor and graphics time at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessReading {
    pub processes: Vec<platform::usage::ProcessTimes>,
    /// Running time of each process's busiest GPU engine; `None` when unknown.
    pub gpu: Option<std::collections::HashMap<u32, std::time::Duration>>,
    /// Busy time of all cores together; `None` when unknown.
    pub busy: Option<std::time::Duration>,
}

/// Reads every process's times (docs/adr/0004-app-usage.md).
pub trait Processes: Send {
    fn read(&mut self) -> io::Result<ProcessReading>;
}

/// One battery, read synchronously.
pub trait Device: Send {
    fn identity(&self) -> Result<Identity, DeviceError>;
    fn information(&self) -> Result<Information, DeviceError>;
    fn status(&self) -> Result<Status, DeviceError>;
    /// A second handle that waits for changes on a thread of its own.
    fn waiter(&self) -> Result<WaitHandle, DeviceError>;
}

/// A waiter, and what cancels it from another thread.
pub struct WaitHandle {
    pub waiter: Box<dyn Waiter>,
    pub cancel: Arc<dyn Cancel>,
}

impl std::fmt::Debug for WaitHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaitHandle").finish_non_exhaustive()
    }
}

pub trait Waiter: Send {
    /// The status once `wait` is met or times out, or `None` once cancelled.
    fn wait(&mut self, wait: Wait) -> Result<Option<Status>, DeviceError>;
}

/// Ends the wait in progress and every later one.
pub trait Cancel: Send + Sync {
    fn cancel(&self);
}

/// Where readings are kept.
pub trait History: Send + 'static {
    fn register(
        &self,
        facts: &BatteryFacts,
        fingerprint: Fingerprint,
        seen: Timestamp,
    ) -> Result<Registered, DbError>;
    fn write(&self, batch: &Batch) -> Result<(), DbError>;
    /// Deletes programs' work recorded before `before`.
    fn forget_usage_before(&self, before: Timestamp) -> Result<(), DbError>;
}

impl History for store::Db {
    fn register(
        &self,
        facts: &BatteryFacts,
        fingerprint: Fingerprint,
        seen: Timestamp,
    ) -> Result<Registered, DbError> {
        store::Db::register(self, facts, fingerprint, seen)
    }

    fn write(&self, batch: &Batch) -> Result<(), DbError> {
        store::Db::write(self, batch)
    }

    fn forget_usage_before(&self, before: Timestamp) -> Result<(), DbError> {
        store::Db::forget_usage_before(self, before).map(|_| ())
    }
}

/// The wall clock. Durations are measured with `Instant`; this only stamps readings.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Timestamp;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_system(std::time::SystemTime::now()).unwrap_or(Timestamp::from_unix_ms(0))
    }
}
