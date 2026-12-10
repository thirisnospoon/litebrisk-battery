//! Batteries, notifications and a clock that tests control.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use domain::{BatteryFacts, Fingerprint, Timestamp};
use platform::battery::{Information, Status, Wait};
use platform::notify::PowerEvent;

use crate::source::{
    Cancel, Clock, Device, DeviceError, Identity, PowerHandler, Provider, WaitHandle, Waiter,
};
use crate::watch::met;

#[derive(Clone, Debug)]
pub(crate) struct FakeBattery {
    pub(crate) serial: String,
    /// Changes when the battery is replaced, as a driver's tag does.
    pub(crate) tag: u32,
    pub(crate) present: bool,
    pub(crate) facts: BatteryFacts,
    pub(crate) information: Information,
    pub(crate) status: Status,
    /// Every wait returns at once, as some drivers do.
    pub(crate) ignores_waits: bool,
    /// A wait also returns on any change of the status, met or not, as the reference
    /// laptop's driver does.
    pub(crate) wakes_on_any_change: bool,
}

impl FakeBattery {
    pub(crate) fn new(serial: &str) -> Self {
        Self {
            serial: serial.into(),
            tag: 1,
            present: true,
            facts: BatteryFacts {
                manufacturer: Some("BYD".into()),
                device_name: Some("L22B3PG1".into()),
                chemistry: Some("LiP".into()),
                relative: false,
                designed_capacity: Some(60_000),
            },
            information: Information {
                system_battery: true,
                relative: false,
                rechargeable: true,
                chemistry: Some("LiP".into()),
                designed_capacity: Some(60_000),
                full_charged_capacity: Some(61_140),
                cycle_count: Some(215),
                default_alert1: Some(3_000),
                default_alert2: Some(1_000),
            },
            status: Status {
                power_online: false,
                charging: false,
                discharging: true,
                critical: false,
                capacity: Some(50_000),
                voltage_mv: Some(16_100),
                rate: Some(-7_500),
            },
            ignores_waits: false,
            wakes_on_any_change: false,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) batteries: Vec<FakeBattery>,
    pub(crate) list_fails: bool,
    /// Every wait call so far, to tell a sleeping watch from a spinning one.
    pub(crate) waits: usize,
    /// What reading the processes gives; reading fails while it is `None`.
    pub(crate) processes: Option<crate::ProcessReading>,
    pub(crate) process_reads: usize,
}

#[derive(Default)]
pub(crate) struct World {
    state: Mutex<State>,
    changed: Condvar,
    handler: Mutex<Option<PowerHandler>>,
}

impl std::fmt::Debug for World {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("World").finish_non_exhaustive()
    }
}

impl World {
    pub(crate) fn new(batteries: Vec<FakeBattery>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                batteries,
                ..State::default()
            }),
            ..Self::default()
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the batteries and wakes the waits.
    pub(crate) fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    pub(crate) fn waits(&self) -> usize {
        self.lock().waits
    }

    /// How many times the processes were read.
    pub(crate) fn lock_reads(&self) -> usize {
        self.lock().process_reads
    }

    /// Delivers a power notification as the system would.
    pub(crate) fn notify(&self, event: PowerEvent) {
        let handler = self.handler.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handler) = handler.as_ref() {
            handler(event);
        }
    }
}

#[derive(Debug)]
pub(crate) struct FakeProvider(pub(crate) Arc<World>);

impl Provider for FakeProvider {
    fn batteries(&mut self) -> io::Result<Vec<Box<dyn Device>>> {
        let state = self.0.lock();
        if state.list_fails {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(state
            .batteries
            .iter()
            .enumerate()
            .filter(|(_, b)| b.present)
            .map(|(index, b)| {
                Box::new(FakeDevice {
                    world: self.0.clone(),
                    index,
                    tag: b.tag,
                }) as Box<dyn Device>
            })
            .collect())
    }

    fn subscribe(&mut self, handler: PowerHandler) -> io::Result<Box<dyn Send>> {
        *self.0.handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
        Ok(Box::new(()))
    }

    fn processes(&mut self) -> Option<Box<dyn crate::Processes>> {
        Some(Box::new(FakeProcesses(self.0.clone())))
    }
}

struct FakeProcesses(Arc<World>);

impl crate::Processes for FakeProcesses {
    fn read(&mut self) -> io::Result<crate::ProcessReading> {
        let mut state = self.0.lock();
        state.process_reads += 1;
        state
            .processes
            .clone()
            .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

#[derive(Debug)]
struct FakeDevice {
    world: Arc<World>,
    index: usize,
    tag: u32,
}

fn find(state: &State, index: usize, tag: u32) -> Result<&FakeBattery, DeviceError> {
    state
        .batteries
        .get(index)
        .filter(|b| b.present && b.tag == tag)
        .ok_or(DeviceError::Gone)
}

impl Device for FakeDevice {
    fn identity(&self) -> Result<Identity, DeviceError> {
        let state = self.world.lock();
        let b = find(&state, self.index, self.tag)?;
        Ok(Identity {
            facts: b.facts.clone(),
            fingerprint: Fingerprint::of(&b.facts, Some(&b.serial), None),
        })
    }

    fn information(&self) -> Result<Information, DeviceError> {
        Ok(find(&self.world.lock(), self.index, self.tag)?
            .information
            .clone())
    }

    fn status(&self) -> Result<Status, DeviceError> {
        Ok(find(&self.world.lock(), self.index, self.tag)?.status)
    }

    fn waiter(&self) -> Result<WaitHandle, DeviceError> {
        let cancelled = Arc::new(AtomicBool::new(false));
        Ok(WaitHandle {
            waiter: Box::new(FakeWaiter {
                world: self.world.clone(),
                index: self.index,
                tag: self.tag,
                cancelled: cancelled.clone(),
            }),
            cancel: Arc::new(FakeCancel {
                world: self.world.clone(),
                cancelled,
            }),
        })
    }
}

struct FakeWaiter {
    world: Arc<World>,
    index: usize,
    tag: u32,
    cancelled: Arc<AtomicBool>,
}

impl Waiter for FakeWaiter {
    fn wait(&mut self, wait: Wait) -> Result<Option<Status>, DeviceError> {
        let deadline = (wait.timeout_ms != Wait::FOREVER)
            .then(|| Instant::now() + Duration::from_millis(u64::from(wait.timeout_ms)));
        let mut state = self.world.lock();
        state.waits += 1;
        let at_start = find(&state, self.index, self.tag)?.status;
        loop {
            if self.cancelled.load(Ordering::Acquire) {
                return Ok(None);
            }
            let battery = find(&state, self.index, self.tag)?;
            let woken = battery.wakes_on_any_change && battery.status != at_start;
            if wait.timeout_ms == 0 || battery.ignores_waits || woken || met(&wait, &battery.status)
            {
                return Ok(Some(battery.status));
            }
            state = match deadline {
                None => self
                    .world
                    .changed
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner()),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(Some(battery.status));
                    }
                    self.world
                        .changed
                        .wait_timeout(state, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        }
    }
}

struct FakeCancel {
    world: Arc<World>,
    cancelled: Arc<AtomicBool>,
}

impl Cancel for FakeCancel {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // Taking the lock first means a waiter is either before its check or asleep.
        self.world.update(|_| {});
    }
}

/// A wall clock that moves one millisecond each time it is read, so every reading has its
/// own time.
#[derive(Debug)]
pub(crate) struct FakeClock(AtomicI64);

impl FakeClock {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(1_765_000_000_000)))
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_ms(self.0.fetch_add(1, Ordering::Relaxed))
    }
}
