use std::sync::{Arc, mpsc};
use std::time::Instant;

use domain::{BatteryId, ChargeState, Event, EventKind, Health, Sample, Timestamp, Trigger};
use platform::battery::{Information, Status};
use platform::notify::{PowerEvent, PowerSource};
use store::Batch;

use crate::source::{Clock, Device, DeviceError, History, Identity, Processes, Provider};
use crate::usage::{Heavy, Tracker};
use crate::watch::{Watch, WatchConfig};
use crate::{BatteryView, Config, HistoryState, Message, Snapshot};

type Publish = Box<dyn Fn(Arc<Snapshot>) + Send>;

struct Slot {
    /// Tells this slot's reports from those of a slot it replaced.
    key: u64,
    device: Box<dyn Device>,
    identity: Identity,
    id: Option<BatteryId>,
    information: Information,
    information_read: Instant,
    latest: Sample,
    kept: Option<(Instant, Sample)>,
    watch: Option<Watch>,
}

pub(crate) struct Hub {
    provider: Box<dyn Provider>,
    history: Option<Box<dyn History>>,
    history_state: HistoryState,
    clock: Arc<dyn Clock>,
    config: Config,
    messages: mpsc::Sender<Message>,
    publish: Publish,
    slots: Vec<Slot>,
    next_key: u64,
    visible: bool,
    suspended: bool,
    next_poll: Instant,
    on_ac: Option<bool>,
    saver: Option<bool>,
    scheme: Option<String>,
    problem: Option<String>,
    unwritten: Batch,
    unwritten_since: Option<Instant>,
    dropped: usize,
    processes: Option<Box<dyn Processes>>,
    tracker: Tracker,
    /// When programs' times are read next; `None` while they are not read at all.
    next_usage: Option<Instant>,
    heavy: Vec<Heavy>,
    forgotten: Option<Instant>,
}

impl Hub {
    pub(crate) fn new(
        mut provider: Box<dyn Provider>,
        history: Result<Box<dyn History>, String>,
        clock: Arc<dyn Clock>,
        config: Config,
        messages: mpsc::Sender<Message>,
        publish: Publish,
    ) -> Self {
        let (history, history_state) = match history {
            Ok(history) => (Some(history), HistoryState::Saving),
            Err(reason) => (None, HistoryState::Unavailable(reason)),
        };
        let processes = provider.processes();
        Self {
            processes,
            tracker: Tracker::default(),
            next_usage: None,
            heavy: Vec::new(),
            forgotten: None,
            provider,
            history,
            history_state,
            clock,
            config,
            messages,
            publish,
            slots: Vec::new(),
            next_key: 0,
            visible: false,
            suspended: false,
            next_poll: Instant::now(),
            on_ac: None,
            saver: None,
            scheme: None,
            problem: None,
            unwritten: Batch::default(),
            unwritten_since: None,
            dropped: 0,
        }
    }

    pub(crate) fn run(mut self, inbox: &mpsc::Receiver<Message>) {
        self.event(EventKind::Started, None, None);
        self.enumerate(Trigger::Start, true);
        self.write_if_due();
        self.publish();
        loop {
            let poll = (self.visible && !self.suspended).then_some(self.next_poll);
            let deadline = match (poll, self.next_usage) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let message = if let Some(deadline) = deadline {
                let left = deadline.saturating_duration_since(Instant::now());
                match inbox.recv_timeout(left) {
                    Ok(message) => Some(message),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match inbox.recv() {
                    Ok(message) => Some(message),
                    Err(_) => return,
                }
            };
            match message {
                None => {}
                Some(Message::Report { key, result }) => self.report(key, result),
                Some(Message::Power(event)) => self.power(event),
                Some(Message::Visible(visible)) => self.set_visible(visible),
                Some(Message::Stop(done)) => {
                    self.event(EventKind::Stopped, None, None);
                    self.write();
                    self.slots.clear();
                    let _ = done.send(());
                    return;
                }
            }
            // Checked after every message, so a stream of messages cannot hold polls off.
            if self.visible && !self.suspended && Instant::now() >= self.next_poll {
                self.poll();
            }
            self.usage();
            self.write_if_due();
            self.publish();
        }
    }

    /// Lists the batteries again: keeps none of the current slots, records which batteries
    /// appeared and which went away, and starts a watch for each.
    fn enumerate(&mut self, trigger: Trigger, first: bool) {
        let before: Vec<_> = self
            .slots
            .drain(..)
            .map(|s| (s.identity.fingerprint, s.id))
            .collect();
        let devices = match self.provider.batteries() {
            Ok(devices) => {
                self.problem = None;
                devices
            }
            Err(e) => {
                self.problem = Some(format!("The batteries cannot be read: {e}"));
                Vec::new()
            }
        };
        for device in devices {
            match self.open(device, trigger) {
                Ok((slot, new_in_history)) => {
                    let appeared = !before.iter().any(|(f, _)| *f == slot.identity.fingerprint);
                    if new_in_history || (appeared && !first) {
                        self.event(EventKind::BatteryAdded, slot.id, None);
                    }
                    let kept = (Instant::now(), slot.latest);
                    self.unwritten_samples(slot.id, slot.latest);
                    self.slots.push(Slot {
                        kept: Some(kept),
                        ..slot
                    });
                }
                Err(DeviceError::Gone) => {}
                Err(DeviceError::Io(e)) => {
                    self.problem = Some(format!("A battery cannot be read: {e}"));
                }
            }
        }
        for (fingerprint, id) in before {
            if !self
                .slots
                .iter()
                .any(|s| s.identity.fingerprint == fingerprint)
            {
                self.event(EventKind::BatteryRemoved, id, None);
            }
        }
    }

    /// Reads a battery for the first time, registers it and starts its watch. Returns the
    /// slot and whether the history had never seen the battery.
    fn open(
        &mut self,
        device: Box<dyn Device>,
        trigger: Trigger,
    ) -> Result<(Slot, bool), DeviceError> {
        let identity = device.identity()?;
        let information = device.information()?;
        let status = device.status()?;
        let now = self.clock.now();
        let (id, new) = match &self.history {
            Some(history) => match history.register(&identity.facts, identity.fingerprint, now) {
                Ok(registered) => (Some(registered.id), registered.new),
                Err(e) => {
                    self.history_state = HistoryState::Failing(e.to_string());
                    (None, false)
                }
            },
            None => (None, false),
        };
        let latest = sample(&status, &information, trigger, now);
        let key = self.next_key;
        self.next_key += 1;
        let watch = self.watch(
            device.as_ref(),
            key,
            status,
            information.full_charged_capacity,
        );
        Ok((
            Slot {
                key,
                device,
                identity,
                id,
                information,
                information_read: Instant::now(),
                latest,
                kept: None,
                watch,
            },
            new,
        ))
    }

    fn watch(
        &mut self,
        device: &dyn Device,
        key: u64,
        status: Status,
        full_charged: Option<u32>,
    ) -> Option<Watch> {
        let config = WatchConfig {
            battery_timeout: self.config.battery_timeout,
            fallback_every: self.config.fallback_every,
        };
        let messages = self.messages.clone();
        let started = device.waiter().and_then(|handle| {
            Watch::start(handle, status, full_charged, config, move |result| {
                let _ = messages.send(Message::Report { key, result });
            })
            .map_err(DeviceError::Io)
        });
        match started {
            Ok(watch) => Some(watch),
            // Polling while visible and power changes still read the battery.
            Err(e) => {
                self.problem = Some(format!("Changes to a battery cannot be watched: {e}"));
                None
            }
        }
    }

    fn report(&mut self, key: u64, result: Result<Status, DeviceError>) {
        let Some(index) = self.slots.iter().position(|s| s.key == key) else {
            return;
        };
        match result {
            Ok(status) => self.reading(index, status, Trigger::Wait),
            Err(DeviceError::Gone) => self.enumerate(Trigger::Start, false),
            Err(DeviceError::Io(e)) => {
                self.slots[index].watch = None;
                self.problem = Some(format!("Changes to a battery cannot be watched: {e}"));
            }
        }
    }

    fn poll(&mut self) {
        self.next_poll = Instant::now() + self.config.poll_every;
        self.read_all(Trigger::Poll);
    }

    fn read_all(&mut self, trigger: Trigger) {
        for index in 0..self.slots.len() {
            match self.slots[index].device.status() {
                Ok(status) => self.reading(index, status, trigger),
                Err(DeviceError::Gone) => {
                    self.enumerate(Trigger::Start, false);
                    return;
                }
                Err(DeviceError::Io(e)) => {
                    self.problem = Some(format!("A battery cannot be read: {e}"));
                }
            }
        }
    }

    fn reading(&mut self, index: usize, status: Status, trigger: Trigger) {
        let information_every = self.config.information_every;
        let slot = &mut self.slots[index];
        if slot.information_read.elapsed() >= information_every {
            match slot.device.information() {
                Ok(information) => {
                    slot.information = information;
                    slot.information_read = Instant::now();
                }
                Err(DeviceError::Gone) => {
                    self.enumerate(Trigger::Start, false);
                    return;
                }
                Err(DeviceError::Io(_)) => {}
            }
        }
        let slot = &mut self.slots[index];
        let new = sample(&status, &slot.information, trigger, self.clock.now());
        let keep = trigger != Trigger::Poll
            || match &slot.kept {
                None => true,
                Some((at, kept)) => {
                    new.changes_state_from(kept) || at.elapsed() >= self.config.keep_every
                }
            };
        slot.latest = new;
        if keep {
            slot.kept = Some((Instant::now(), new));
            let id = slot.id;
            self.unwritten_samples(id, new);
        }
    }

    fn power(&mut self, event: PowerEvent) {
        match event {
            PowerEvent::Source(source) => {
                let on_ac = matches!(source, PowerSource::Ac);
                let changed = self.on_ac.is_some_and(|was| was != on_ac);
                self.on_ac = Some(on_ac);
                if changed {
                    let kind = if on_ac {
                        EventKind::OnAc
                    } else {
                        EventKind::OnBattery
                    };
                    self.event(kind, None, None);
                    if !self.suspended {
                        self.read_all(Trigger::PowerChange);
                    }
                }
            }
            PowerEvent::BatterySaver(on) => {
                if self.saver.is_some_and(|was| was != on) {
                    let kind = if on {
                        EventKind::SaverOn
                    } else {
                        EventKind::SaverOff
                    };
                    self.event(kind, None, None);
                }
                self.saver = Some(on);
            }
            PowerEvent::ActiveScheme(guid) => {
                let text = platform::power::guid_text(&guid);
                if self.scheme.as_ref().is_some_and(|was| *was != text) {
                    self.event(EventKind::SchemeChanged, None, Some(text.clone()));
                }
                self.scheme = Some(text);
            }
            // The driver waits already follow the charge, battery by battery.
            PowerEvent::BatteryPercent(_) => {}
            PowerEvent::Suspend => {
                if !self.suspended {
                    self.suspended = true;
                    self.event(EventKind::Suspend, None, None);
                    for slot in &mut self.slots {
                        slot.watch = None;
                    }
                    self.write();
                }
            }
            // Windows may report a resume twice, once for the system and once for the user.
            PowerEvent::Resume => {
                if self.suspended {
                    self.suspended = false;
                    self.event(EventKind::Resume, None, None);
                    self.enumerate(Trigger::Resume, false);
                    self.next_poll = Instant::now();
                }
            }
        }
    }

    /// Reads programs' times once a minute while on battery and awake, and stops reading
    /// them otherwise (docs/adr/0004-app-usage.md).
    fn usage(&mut self) {
        let active = self.on_ac == Some(false) && !self.suspended && self.processes.is_some();
        let now = Instant::now();
        match (active, self.next_usage) {
            (false, None) => return,
            (false, Some(_)) => {
                self.next_usage = None;
                self.tracker.reset();
                self.heavy.clear();
                return;
            }
            (true, None) => {
                // The first reading only sets where the next one counts from.
                self.tracker.reset();
                self.read_usage(now);
                self.next_usage = Some(now + self.config.usage_every);
                return;
            }
            (true, Some(due)) if now < due => return,
            (true, Some(due)) => {
                self.read_usage(now);
                let next = due + self.config.usage_every;
                self.next_usage = Some(if next > now {
                    next
                } else {
                    now + self.config.usage_every
                });
            }
        }
        self.forget_old_usage(now);
    }

    fn read_usage(&mut self, now: Instant) {
        let Some(processes) = self.processes.as_mut() else {
            return;
        };
        match processes.read() {
            Ok(reading) => {
                let minute =
                    self.tracker
                        .read(now, self.clock.now(), self.config.usage_every, reading);
                if !minute.rows.is_empty() {
                    self.unwritten.usage.extend(minute.rows);
                    self.unwritten_since.get_or_insert_with(Instant::now);
                    self.limit_unwritten();
                }
                self.heavy = minute.heavy;
            }
            // A failed reading leaves a gap; the next one starts over from it.
            Err(_) => self.tracker.reset(),
        }
    }

    /// Deletes programs' work older than [`store::USAGE_KEPT`], once a day at most.
    fn forget_old_usage(&mut self, now: Instant) {
        const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
        if self
            .forgotten
            .is_some_and(|at| now.duration_since(at) < DAY)
        {
            return;
        }
        let Some(history) = &self.history else {
            return;
        };
        let cutoff = Timestamp::from_unix_ms(
            self.clock
                .now()
                .unix_ms()
                .saturating_sub(store::USAGE_KEPT.as_millis() as i64),
        );
        if history.forget_usage_before(cutoff).is_ok() {
            self.forgotten = Some(now);
        }
    }

    fn set_visible(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.next_poll = Instant::now();
        } else {
            self.write();
        }
    }

    fn event(&mut self, kind: EventKind, battery: Option<BatteryId>, detail: Option<String>) {
        self.unwritten.events.push(Event {
            at: self.clock.now(),
            kind,
            battery,
            detail,
        });
        self.unwritten_since.get_or_insert_with(Instant::now);
        self.limit_unwritten();
    }

    fn unwritten_samples(&mut self, battery: Option<BatteryId>, sample: Sample) {
        // Without a row for the battery there is nothing to attach the reading to.
        if let Some(battery) = battery {
            self.unwritten.samples.push((battery, sample));
            self.unwritten_since.get_or_insert_with(Instant::now);
            self.limit_unwritten();
        }
    }

    fn limit_unwritten(&mut self) {
        let max = self.config.max_unwritten;
        let samples = self.unwritten.samples.len().saturating_sub(max);
        let events = self.unwritten.events.len().saturating_sub(max);
        let usage = self.unwritten.usage.len().saturating_sub(max);
        self.unwritten.samples.drain(..samples);
        self.unwritten.events.drain(..events);
        self.unwritten.usage.drain(..usage);
        self.dropped += samples + events + usage;
    }

    fn write_if_due(&mut self) {
        let due = !self.visible
            || self
                .unwritten_since
                .is_some_and(|since| since.elapsed() >= self.config.write_after);
        if due {
            self.write();
        }
    }

    fn write(&mut self) {
        if self.unwritten.is_empty() {
            return;
        }
        let Some(history) = &self.history else {
            self.unwritten = Batch::default();
            self.unwritten_since = None;
            return;
        };
        let mut batch = self.unwritten.clone();
        if self.dropped > 0 {
            batch.events.push(Event {
                at: self.clock.now(),
                kind: EventKind::SamplesDropped,
                battery: None,
                detail: Some(self.dropped.to_string()),
            });
        }
        match history.write(&batch) {
            Ok(()) => {
                self.unwritten = Batch::default();
                self.unwritten_since = None;
                self.dropped = 0;
                self.history_state = HistoryState::Saving;
            }
            Err(e) if e.is_refused_data() => {
                // Writing the same rows again would fail again.
                self.dropped += self.unwritten.samples.len()
                    + self.unwritten.events.len()
                    + self.unwritten.usage.len();
                self.unwritten = Batch::default();
                self.unwritten_since = None;
                self.history_state = HistoryState::Failing(e.to_string());
            }
            Err(e) => self.history_state = HistoryState::Failing(e.to_string()),
        }
    }

    fn publish(&self) {
        let snapshot = Snapshot {
            batteries: self
                .slots
                .iter()
                .map(|s| BatteryView {
                    id: s.id,
                    facts: s.identity.facts.clone(),
                    health: Health::from_capacities(
                        s.identity.facts.designed_capacity,
                        s.information.full_charged_capacity,
                        s.identity.facts.relative,
                    ),
                    latest: s.latest,
                })
                .collect(),
            on_ac: self.on_ac,
            battery_saver: self.saver,
            history: self.history_state.clone(),
            problem: self.problem.clone(),
            heavy: self.heavy.clone(),
        };
        (self.publish)(Arc::new(snapshot));
    }
}

fn sample(status: &Status, information: &Information, trigger: Trigger, at: Timestamp) -> Sample {
    let full_charged = information.full_charged_capacity;
    Sample {
        at,
        trigger,
        power_online: status.power_online,
        state: ChargeState::classify(
            status.power_online,
            status.charging,
            status.discharging,
            status.capacity,
            full_charged,
        ),
        remaining: status.capacity,
        full_charged,
        rate: status.rate,
        voltage_mv: status.voltage_mv,
        cycle_count: information.cycle_count,
    }
}
