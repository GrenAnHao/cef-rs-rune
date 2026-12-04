//! Coalescing UI wake-up bridge between CEF worker threads and Rune's `Waker`.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use cef_rs_component::UiWakeSender;
use cef_rs_core::ports::{EngineError, UiDispatcher};

/// Dispatches CEF UI wake-ups to both an optional `UiWakeSender` channel and
/// Rune's window [`rune::Waker`].
///
/// Multiple notifications before the UI thread polls collapse into a single
/// `dirty` flag so no wakeups are lost even before `bind_waker` is called in
/// `App::on_window`.
pub struct RuneUiDispatcher {
    wake_tx: Option<UiWakeSender>,
    waker: Mutex<Option<rune::Waker>>,
    dirty: AtomicBool,
}

impl RuneUiDispatcher {
    /// Creates a new dispatcher, optionally forwarding wakes to `wake_tx` as well
    /// as the bound `rune::Waker`.
    #[must_use]
    pub fn new(wake_tx: Option<UiWakeSender>) -> Arc<Self> {
        Arc::new(Self {
            wake_tx,
            waker: Mutex::new(None),
            dirty: AtomicBool::new(false),
        })
    }

    /// Binds the Rune window waker once `App::on_window` provides it.
    ///
    /// If any wakes arrived while `waker` was unbound, the newly bound waker
    /// is invoked immediately so pending updates are not stranded.
    pub fn bind_waker(&self, waker: rune::Waker) {
        let should_wake = self.dirty.swap(false, Ordering::AcqRel);
        let wake_clone = waker.clone();
        *self
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(waker);
        if should_wake {
            (wake_clone)();
        }
    }

    /// Clears the bound waker when the window is released.
    pub fn clear_waker(&self) {
        *self
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Returns whether a wake has arrived since the last `take_dirty` / `bind_waker`.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    /// Consumes the pending dirty flag.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }
}

impl UiDispatcher for RuneUiDispatcher {
    fn wake(&self) -> Result<(), EngineError> {
        self.dirty.store(true, Ordering::Release);
        let channel_res = match &self.wake_tx {
            Some(tx) => tx.wake(),
            None => Ok(()),
        };
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            self.dirty.store(false, Ordering::Release);
            (waker)();
        }
        channel_res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn coalesces_pre_bind_wakes_and_fires_on_bind() {
        let (tx, _rx) = cef_rs_component::ui::dispatcher::channel();
        let dispatcher = RuneUiDispatcher::new(Some(tx));
        assert!(!dispatcher.is_dirty());

        dispatcher.wake().expect("first wake");
        dispatcher.wake().expect("coalesced wake");
        assert!(dispatcher.is_dirty());

        let count = Arc::new(AtomicUsize::new(0));
        let count_cb = Arc::clone(&count);
        let waker: rune::Waker = Arc::new(move || {
            count_cb.fetch_add(1, Ordering::Relaxed);
        });
        dispatcher.bind_waker(waker);

        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(!dispatcher.is_dirty());

        dispatcher.wake().expect("post-bind wake");
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn works_without_channel_and_clears_waker() {
        let dispatcher = RuneUiDispatcher::new(None);
        let count = Arc::new(AtomicUsize::new(0));
        let count_cb = Arc::clone(&count);
        dispatcher.bind_waker(Arc::new(move || {
            count_cb.fetch_add(1, Ordering::Relaxed);
        }));
        dispatcher.wake().expect("wake with bound waker");
        assert_eq!(count.load(Ordering::Relaxed), 1);

        dispatcher.clear_waker();
        dispatcher.wake().expect("wake after clear");
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(dispatcher.take_dirty());
        assert!(!dispatcher.take_dirty());
    }
}
