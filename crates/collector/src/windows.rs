//! The provider for this machine, on the platform crate.

use std::io;
use std::sync::Arc;

use domain::{BatteryFacts, Fingerprint};
use platform::battery::{self, Battery, Information, Status, Wait};

use crate::source::{
    Cancel, Device, DeviceError, Identity, PowerHandler, ProcessReading, Processes, Provider,
    WaitHandle, Waiter,
};

/// The system batteries and power notifications of this machine.
#[derive(Debug, Default)]
pub struct SystemProvider;

impl Provider for SystemProvider {
    fn batteries(&mut self) -> io::Result<Vec<Box<dyn Device>>> {
        let mut found: Vec<Box<dyn Device>> = Vec::new();
        for path in battery::list()? {
            let device = match Battery::open(&path) {
                Ok(device) => device,
                // An empty bay, or a battery that went away between listing and opening.
                Err(battery::Error::Empty | battery::Error::TagChanged) => continue,
                Err(battery::Error::Io(e)) => return Err(e),
            };
            // A UPS or a peripheral's battery does not power this machine.
            match device.information() {
                Ok(info) if !info.system_battery => continue,
                Ok(_) => found.push(Box::new(SystemBattery(device))),
                Err(battery::Error::Empty | battery::Error::TagChanged) => continue,
                Err(battery::Error::Io(e)) => return Err(e),
            }
        }
        Ok(found)
    }

    fn subscribe(&mut self, handler: PowerHandler) -> io::Result<Box<dyn Send>> {
        Ok(Box::new(platform::notify::subscribe(handler)?))
    }

    fn processes(&mut self) -> Option<Box<dyn Processes>> {
        Some(Box::new(SystemProcesses { gpu: None }))
    }
}

#[derive(Debug)]
struct SystemBattery(Battery);

fn device_error(e: battery::Error) -> DeviceError {
    match e {
        battery::Error::TagChanged | battery::Error::Empty => DeviceError::Gone,
        battery::Error::Io(e) => DeviceError::Io(e),
    }
}

impl Device for SystemBattery {
    fn identity(&self) -> Result<Identity, DeviceError> {
        let info = self.0.information().map_err(device_error)?;
        let facts = BatteryFacts {
            manufacturer: self.0.manufacturer().map_err(device_error)?,
            device_name: self.0.device_name().map_err(device_error)?,
            chemistry: info.chemistry,
            relative: info.relative,
            designed_capacity: info.designed_capacity,
        };
        let serial = self.0.serial_number().map_err(device_error)?;
        let unique = self.0.unique_id().map_err(device_error)?;
        let fingerprint = Fingerprint::of(&facts, serial.as_deref(), unique.as_deref());
        Ok(Identity { facts, fingerprint })
    }

    fn information(&self) -> Result<Information, DeviceError> {
        self.0.information().map_err(device_error)
    }

    fn status(&self) -> Result<Status, DeviceError> {
        self.0.status().map_err(device_error)
    }

    fn waiter(&self) -> Result<WaitHandle, DeviceError> {
        let waiter = self.0.waiter().map_err(device_error)?;
        let cancel = Arc::new(SystemCancel(battery::Cancel::new()?));
        Ok(WaitHandle {
            waiter: Box::new(SystemWaiter {
                waiter,
                cancel: cancel.clone(),
            }),
            cancel,
        })
    }
}

#[derive(Debug)]
struct SystemCancel(battery::Cancel);

impl Cancel for SystemCancel {
    fn cancel(&self) {
        self.0.cancel();
    }
}

#[derive(Debug)]
struct SystemWaiter {
    waiter: battery::Waiter,
    cancel: Arc<SystemCancel>,
}

impl Waiter for SystemWaiter {
    fn wait(&mut self, wait: Wait) -> Result<Option<Status>, DeviceError> {
        self.waiter.wait(wait, &self.cancel.0).map_err(device_error)
    }
}

/// This machine's processes. The GPU counters open on first use and are opened again after a
/// failure, so a driver that publishes them late is still picked up.
struct SystemProcesses {
    gpu: Option<platform::usage::GpuCounters>,
}

impl Processes for SystemProcesses {
    fn read(&mut self) -> io::Result<ProcessReading> {
        let processes = platform::usage::processes()?;
        if self.gpu.is_none() {
            self.gpu = platform::usage::GpuCounters::open().ok();
        }
        let gpu = match self.gpu.as_mut().map(|g| g.read()) {
            Some(Ok(gpu)) => Some(gpu),
            Some(Err(_)) => {
                self.gpu = None;
                None
            }
            None => None,
        };
        Ok(ProcessReading {
            processes,
            gpu,
            busy: platform::usage::system_busy().ok(),
        })
    }
}
