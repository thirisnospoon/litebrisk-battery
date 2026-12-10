//! Reads the batteries and power state, keeps the latest snapshot for the window and writes
//! the history (docs/adr/0002-collection.md, docs/adr/0003-storage.md).
//!
//! One thread, the hub, owns all state. Battery waits, power notifications and the window
//! send it messages; it sleeps in `recv` while nothing happens, and polls only while the
//! window is visible.

mod hub;
mod source;
mod usage;
mod watch;
mod windows;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;

use std::io;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use domain::{BatteryFacts, BatteryId, Health, Sample};

pub use source::{
    Cancel, Clock, Device, DeviceError, History, Identity, PowerHandler, ProcessReading, Processes,
    Provider, SystemClock, WaitHandle, Waiter,
};
pub use usage::Heavy;
pub use windows::SystemProvider;

/// How often things happen. The defaults are the ones in the ADRs; tests shorten them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Reading every battery while the window is visible.
    pub poll_every: Duration,
    /// While polling, a reading is kept in the history at most this often, unless the power
    /// source or charge state changed.
    pub keep_every: Duration,
    /// While the window is visible, readings are written once the oldest unwritten one is
    /// this old. While hidden, each is written at once.
    pub write_after: Duration,
    /// The longest a driver wait lasts on battery power.
    pub battery_timeout: Duration,
    /// How often a battery whose driver ignores waits is read instead.
    pub fallback_every: Duration,
    /// How often the full-charge capacity and cycle count are read again.
    pub information_every: Duration,
    /// Unwritten readings kept while the database refuses writes; older ones are dropped.
    pub max_unwritten: usize,
    /// Reading programs' times while on battery (docs/adr/0004-app-usage.md).
    pub usage_every: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            poll_every: Duration::from_secs(2),
            keep_every: Duration::from_secs(10),
            write_after: Duration::from_secs(30),
            battery_timeout: Duration::from_secs(60),
            fallback_every: Duration::from_secs(60),
            information_every: Duration::from_secs(600),
            // Ten minutes of readings from two batteries polled every 2 s.
            max_unwritten: 600,
            usage_every: Duration::from_secs(60),
        }
    }
}

/// What the window shows. A new one is published after every change.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub batteries: Vec<BatteryView>,
    /// `None` until the system says.
    pub on_ac: Option<bool>,
    pub battery_saver: Option<bool>,
    pub history: HistoryState,
    /// Why the batteries could not be read, when they could not.
    pub problem: Option<String>,
    /// Programs keeping the computer busy on battery for a while now.
    pub heavy: Vec<Heavy>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryView {
    /// `None` while the history is unavailable.
    pub id: Option<BatteryId>,
    pub facts: BatteryFacts,
    pub health: Option<Health>,
    pub latest: Sample,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryState {
    Saving,
    /// The database could not be opened; readings are shown but not kept.
    Unavailable(String),
    /// Writes are failing; readings wait in memory, up to [`Config::max_unwritten`].
    Failing(String),
}

enum Message {
    Report {
        key: u64,
        result: Result<platform::battery::Status, DeviceError>,
    },
    Power(platform::notify::PowerEvent),
    Visible(bool),
    Stop(mpsc::SyncSender<()>),
}

/// The running collector; dropping it writes what is pending and stops every thread.
pub struct Collector {
    messages: mpsc::Sender<Message>,
    hub: Option<JoinHandle<()>>,
    subscription: Option<Box<dyn Send>>,
}

impl std::fmt::Debug for Collector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Collector").finish_non_exhaustive()
    }
}

impl Collector {
    /// Starts collecting. `history` is the database, or why it could not be opened.
    /// `publish` runs on the collector's thread with every new snapshot; it should store it
    /// and wake the window, nothing more.
    pub fn start(
        mut provider: Box<dyn Provider>,
        history: Result<Box<dyn History>, String>,
        clock: Arc<dyn Clock>,
        config: Config,
        publish: impl Fn(Arc<Snapshot>) + Send + 'static,
    ) -> io::Result<Self> {
        let (messages, inbox) = mpsc::channel();
        let power = messages.clone();
        // Without notifications the collector still works from driver waits; the snapshot
        // then leaves the power source and battery saver unknown.
        let subscription = provider
            .subscribe(Box::new(move |event| {
                let _ = power.send(Message::Power(event));
            }))
            .ok();
        let own = messages.clone();
        let hub = std::thread::Builder::new()
            .name("collector".into())
            .spawn(move || {
                hub::Hub::new(provider, history, clock, config, own, Box::new(publish)).run(&inbox)
            })?;
        Ok(Self {
            messages,
            hub: Some(hub),
            subscription,
        })
    }

    /// The window was shown or hidden: polling runs only while it is visible.
    pub fn set_visible(&self, visible: bool) {
        let _ = self.messages.send(Message::Visible(visible));
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        let (done, finished) = mpsc::sync_channel(1);
        if self.messages.send(Message::Stop(done)).is_ok() {
            let _ = finished.recv();
        }
        if let Some(hub) = self.hub.take() {
            let _ = hub.join();
        }
        self.subscription.take();
    }
}
