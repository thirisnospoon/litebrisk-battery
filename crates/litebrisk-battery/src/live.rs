//! Hands the collector's snapshots to the window. The collector's thread puts the newest in
//! a slot and wakes the window once; the window takes whatever is newest when it gets to it,
//! so a burst of readings costs one update, never a queue.

use std::sync::{Arc, Mutex};

use collector::Snapshot;
use futures::StreamExt;
use futures::channel::mpsc;

type Slot = Arc<Mutex<Option<Arc<Snapshot>>>>;

/// The collector's end.
pub(crate) fn publisher() -> (impl Fn(Arc<Snapshot>) + Send + 'static, Receiver) {
    let slot: Slot = Arc::default();
    let (wake, woken) = mpsc::unbounded();
    let theirs = slot.clone();
    let publish = move |snapshot| {
        let Ok(mut slot) = theirs.lock() else {
            return;
        };
        // Only an empty slot needs a wake: a full one has one on its way.
        if slot.replace(snapshot).is_none() {
            let _ = wake.unbounded_send(());
        }
    };
    (publish, Receiver { slot, woken })
}

/// The window's end.
pub(crate) struct Receiver {
    slot: Slot,
    woken: mpsc::UnboundedReceiver<()>,
}

impl Receiver {
    /// The newest snapshot once there is one, or `None` when the collector is gone.
    pub(crate) async fn next(&mut self) -> Option<Arc<Snapshot>> {
        loop {
            self.woken.next().await?;
            if let Some(snapshot) = self.slot.lock().ok().and_then(|mut s| s.take()) {
                return Some(snapshot);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use collector::HistoryState;

    use super::*;

    fn snapshot(n: usize) -> Arc<Snapshot> {
        Arc::new(Snapshot {
            batteries: Vec::new(),
            on_ac: None,
            battery_saver: None,
            history: HistoryState::Unavailable(n.to_string()),
            problem: None,
            heavy: Vec::new(),
        })
    }

    #[test]
    fn a_burst_is_one_update_with_the_newest() {
        let (publish, mut receiver) = publisher();
        for n in 0..100 {
            publish(snapshot(n));
        }
        let first = futures::executor::block_on(receiver.next()).unwrap();
        assert_eq!(first.history, HistoryState::Unavailable("99".into()));
        publish(snapshot(100));
        let next = futures::executor::block_on(receiver.next()).unwrap();
        assert_eq!(next.history, HistoryState::Unavailable("100".into()));
        drop(publish);
        assert!(futures::executor::block_on(receiver.next()).is_none());
    }
}
