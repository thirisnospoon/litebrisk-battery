use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use util::ResultExt;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo},
    System::Performance::QueryPerformanceFrequency,
};

static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0;
    // On systems that run Windows XP or later, the function will always succeed and
    // will thus never return zero.
    unsafe { QueryPerformanceFrequency(&mut frequency).unwrap() };
    frequency as u64
});

const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666); // ~60Hz

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self { interval, f }
    }

    pub(crate) fn wait_for_vsync(&self) {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that. This could happen during normal
        // operation for the first call after the vsync thread becomes non-idle,
        // but it shouldn't happen often.
        if !wait_succeeded || elapsed < VSYNC_INTERVAL_THRESHOLD {
            log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
            std::thread::sleep(self.interval);
        }
    }
}

fn get_dwm_interval() -> Result<Duration> {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }?;
    let interval = retrieve_duration(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND);
    // Check for interval values that are impossibly low. A 29 microsecond
    // interval was seen (from a qpcRefreshPeriod of 60).
    if interval < VSYNC_INTERVAL_THRESHOLD {
        Ok(retrieve_duration(
            timing_info.rateRefresh.uiDenominator as u64,
            timing_info.rateRefresh.uiNumerator as u64,
        ))
    } else {
        Ok(interval)
    }
}

#[inline]
fn retrieve_duration(counts: u64, ticks_per_second: u64) -> Duration {
    let ticks_per_microsecond = ticks_per_second / 1_000_000;
    Duration::from_micros(counts / ticks_per_microsecond)
}

// patch: frame demand, so the vsync thread sleeps while no window has anything to draw.
/// Whether the vsync thread should run another tick.
///
/// The UI thread requests a tick whenever a window receives a message other than
/// `WM_PAINT` (input, resize, a dispatched task: anything that can change what is shown)
/// and whenever a window presents a frame. A tick that draws nothing requests nothing, so
/// the thread blocks until the next message instead of waking the UI thread on every
/// display refresh.
pub(crate) struct FrameDemand {
    requested: std::sync::Mutex<bool>,
    wake: std::sync::Condvar,
}

impl FrameDemand {
    pub(crate) fn new() -> Self {
        Self {
            // The first frame of a new window needs a tick before any message arrives.
            requested: std::sync::Mutex::new(true),
            wake: std::sync::Condvar::new(),
        }
    }

    pub(crate) fn request(&self) {
        let mut requested = self
            .requested
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !*requested {
            *requested = true;
            self.wake.notify_one();
        }
    }

    /// Blocks until a tick is requested, then consumes the request.
    pub(crate) fn wait(&self) {
        let mut requested = self
            .requested
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*requested {
            requested = self
                .wake
                .wait(requested)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *requested = false;
    }
}

#[cfg(test)]
mod frame_demand_tests {
    use super::FrameDemand;
    use std::{sync::Arc, time::Duration};

    #[test]
    fn the_first_tick_needs_no_request() {
        FrameDemand::new().wait();
    }

    #[test]
    fn requests_before_a_wait_collapse_into_one_tick() {
        let demand = FrameDemand::new();
        demand.wait();
        demand.request();
        demand.request();
        demand.wait();
        assert!(!*demand.requested.lock().unwrap());
    }

    #[test]
    fn a_request_wakes_a_waiting_thread() {
        let demand = Arc::new(FrameDemand::new());
        demand.wait();
        let (done, finished) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn({
            let demand = demand.clone();
            move || {
                demand.wait();
                done.send(()).unwrap();
            }
        });
        assert!(finished.recv_timeout(Duration::from_millis(100)).is_err());
        demand.request();
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        waiter.join().unwrap();
    }
}
