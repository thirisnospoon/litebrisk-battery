//! One thread per battery that sleeps in the driver until the battery changes
//! (docs/adr/0002-collection.md).

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use platform::battery::{Battery, Status, Wait};

use crate::source::{Cancel, DeviceError, WaitHandle, Waiter};

/// Spinning returns in a row before the driver is taken to ignore waits and the battery is
/// read on a timer instead.
const STRIKES: u32 = 3;

/// A return this soon with the status exactly as before is a driver ignoring the wait. Drivers
/// also end waits early on any change of their own status, a capacity update inside the band
/// or a new rate; those come seconds apart and are not strikes.
const SPIN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug)]
pub(crate) struct WatchConfig {
    /// How long a wait on battery power may last; on AC a wait has no timeout.
    pub(crate) battery_timeout: Duration,
    /// How often a battery whose driver ignores waits is read instead.
    pub(crate) fallback_every: Duration,
}

/// The wait for a battery in `status`: until the power state changes, the capacity moves by
/// 0.5% of the full charge, or, on battery power only, the timeout passes.
pub(crate) fn plan(status: &Status, full_charged: Option<u32>, config: &WatchConfig) -> Wait {
    let step = (full_charged.unwrap_or(0) / 200).max(1);
    let (low, high) = match status.capacity {
        Some(capacity) => (
            capacity.saturating_sub(step),
            capacity.saturating_add(step).min(u32::MAX - 1),
        ),
        None => (0, u32::MAX - 1),
    };
    let timeout_ms = if status.power_online {
        Wait::FOREVER
    } else {
        u32::try_from(config.battery_timeout.as_millis())
            .unwrap_or(Wait::FOREVER - 1)
            .min(Wait::FOREVER - 1)
    };
    Wait {
        timeout_ms,
        power_state: Battery::power_state_flags(status),
        low,
        high,
    }
}

/// Whether `status` is a reason for `wait` to have returned.
pub(crate) fn met(wait: &Wait, status: &Status) -> bool {
    Battery::power_state_flags(status) != wait.power_state
        || status
            .capacity
            .is_some_and(|c| c < wait.low || c > wait.high)
}

/// A running watch; dropping it cancels the wait and joins the thread.
pub(crate) struct Watch {
    stop: Option<mpsc::Sender<()>>,
    cancel: Arc<dyn Cancel>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").finish_non_exhaustive()
    }
}

impl Watch {
    /// Starts waiting from `first`. `report` gets every status that met a wait or timed out,
    /// and the error that ended the watch, if one did.
    pub(crate) fn start(
        handle: WaitHandle,
        first: Status,
        full_charged: Option<u32>,
        config: WatchConfig,
        report: impl Fn(Result<Status, DeviceError>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let WaitHandle { waiter, cancel } = handle;
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("battery wait".into())
            .spawn(move || run(waiter, first, full_charged, config, &stopped, &report))?;
        Ok(Self {
            stop: Some(stop),
            cancel,
            thread: Some(thread),
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.take();
        self.cancel.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    mut waiter: Box<dyn Waiter>,
    mut status: Status,
    full_charged: Option<u32>,
    config: WatchConfig,
    stopped: &mpsc::Receiver<()>,
    report: &dyn Fn(Result<Status, DeviceError>),
) {
    let mut strikes = 0;
    let mut last = status;
    loop {
        if !matches!(stopped.try_recv(), Err(TryRecvError::Empty)) {
            return;
        }
        // The band stays around the last reported status, so small changes cannot add up
        // unreported.
        let wait = plan(&status, full_charged, &config);
        let started = Instant::now();
        let new = match waiter.wait(wait) {
            Ok(Some(new)) => new,
            Ok(None) => return,
            Err(e) => {
                report(Err(e));
                return;
            }
        };
        let elapsed = started.elapsed();
        let timed_out = wait.timeout_ms != Wait::FOREVER
            && elapsed >= Duration::from_millis(u64::from(wait.timeout_ms)) * 9 / 10;
        let spinning = elapsed < SPIN && new == last;
        last = new;
        if met(&wait, &new) || timed_out {
            strikes = 0;
            status = new;
            report(Ok(new));
        } else if spinning {
            strikes += 1;
            if strikes >= STRIKES {
                return read_on_a_timer(waiter.as_mut(), config.fallback_every, stopped, report);
            }
        } else {
            strikes = 0;
        }
    }
}

/// For drivers that return from every wait at once: read every `period` instead of spinning.
fn read_on_a_timer(
    waiter: &mut dyn Waiter,
    period: Duration,
    stopped: &mpsc::Receiver<()>,
    report: &dyn Fn(Result<Status, DeviceError>),
) {
    let now = Wait {
        timeout_ms: 0,
        power_state: 0,
        low: 0,
        high: u32::MAX - 1,
    };
    loop {
        if !matches!(stopped.recv_timeout(period), Err(RecvTimeoutError::Timeout)) {
            return;
        }
        match waiter.wait(now) {
            Ok(Some(status)) => report(Ok(status)),
            Ok(None) => return,
            Err(e) => {
                report(Err(e));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(online: bool, capacity: Option<u32>) -> Status {
        Status {
            power_online: online,
            charging: false,
            discharging: !online,
            critical: false,
            capacity,
            voltage_mv: Some(16_000),
            rate: Some(-8_000),
        }
    }

    const CONFIG: WatchConfig = WatchConfig {
        battery_timeout: Duration::from_secs(60),
        fallback_every: Duration::from_secs(60),
    };

    #[test]
    fn the_band_is_half_a_percent_of_the_full_charge() {
        let wait = plan(&status(false, Some(50_000)), Some(61_140), &CONFIG);
        assert_eq!((wait.low, wait.high), (49_695, 50_305));
        assert_eq!(wait.timeout_ms, 60_000);
    }

    #[test]
    fn on_ac_a_wait_has_no_timeout() {
        let wait = plan(&status(true, Some(60_000)), Some(61_140), &CONFIG);
        assert_eq!(wait.timeout_ms, Wait::FOREVER);
    }

    #[test]
    fn unknown_or_extreme_capacities_keep_a_valid_band() {
        let unknown = plan(&status(false, None), None, &CONFIG);
        assert_eq!((unknown.low, unknown.high), (0, u32::MAX - 1));
        let tiny = plan(&status(false, Some(0)), Some(10), &CONFIG);
        assert_eq!((tiny.low, tiny.high), (0, 1));
        let huge = plan(&status(false, Some(u32::MAX - 1)), Some(u32::MAX), &CONFIG);
        assert_eq!(huge.high, u32::MAX - 1);
        let long = WatchConfig {
            battery_timeout: Duration::MAX,
            ..CONFIG
        };
        assert_ne!(
            plan(&status(false, None), None, &long).timeout_ms,
            Wait::FOREVER
        );
    }

    #[test]
    fn a_wait_is_met_by_power_or_capacity() {
        let wait = plan(&status(false, Some(50_000)), Some(61_140), &CONFIG);
        assert!(!met(&wait, &status(false, Some(50_000))));
        assert!(!met(&wait, &status(false, Some(49_695))));
        assert!(met(&wait, &status(false, Some(49_694))));
        assert!(met(&wait, &status(true, Some(50_000))));
        assert!(!met(&wait, &status(false, None)));
    }
}
