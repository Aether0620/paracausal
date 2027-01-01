//! What the UI thread and the controller thread share.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use crossbeam_channel::Sender;
use limiter_model::{AppEvent, AppSnapshot, ScreenRect, UiCommand};
use limiter_platform::{frame, system};
use limiter_ui::{Backend, Waker};

use crate::world::Message;

/// From the controller to the UI. Every lock is only held for a moment.
#[derive(Default)]
pub struct Shared {
    snapshot: Mutex<Arc<AppSnapshot>>,
    events: Mutex<Vec<AppEvent>>,
    waker: Mutex<Option<Waker>>,
}

impl Shared {
    pub fn publish(&self, snapshot: AppSnapshot) {
        let snapshot = Arc::new(snapshot);
        *lock(&self.snapshot) = snapshot.clone();
        // Cloned, so that the lock is free while the UI is called.
        let waker = lock(&self.waker).clone();
        if let Some(waker) = waker {
            waker.snapshot_changed(&snapshot);
        }
    }

    pub fn event(&self, event: AppEvent) {
        lock(&self.events).push(event);
        let waker = lock(&self.waker).clone();
        if let Some(waker) = waker {
            waker.event_ready();
        }
    }

    pub fn snapshot(&self) -> Arc<AppSnapshot> {
        lock(&self.snapshot).clone()
    }

    pub fn take_events(&self) -> Vec<AppEvent> {
        std::mem::take(&mut lock(&self.events))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The UI's side of the app.
pub struct AppBackend {
    pub shared: Arc<Shared>,
    pub messages: Sender<Message>,
}

impl Backend for AppBackend {
    fn snapshot(&self) -> Arc<AppSnapshot> {
        self.shared.snapshot()
    }

    fn send(&self, command: UiCommand) {
        // Fails only once the controller has ended, and the window closes then.
        let _ = self.messages.send(Message::Ui(command));
    }

    fn take_events(&self) -> Vec<AppEvent> {
        self.shared.take_events()
    }

    fn set_waker(&self, waker: Waker) {
        *lock(&self.shared.waker) = Some(waker);
    }

    fn screens(&self) -> Vec<ScreenRect> {
        let screen = |s: system::Screen| ScreenRect {
            x: s.x,
            y: s.y,
            width: s.width,
            height: s.height,
        };
        system::screens().into_iter().map(screen).collect()
    }

    fn remove_frame(&self, title: &str) -> bool {
        frame::remove(title)
    }

    fn window(&self, title: &str) -> Option<isize> {
        frame::window(title)
    }

    fn cloak(&self, window: isize, on: bool) -> bool {
        frame::cloak(window, on)
    }

    fn date(&self, time: SystemTime) -> Option<String> {
        Some(system::local_time_of(time)?.date_and_time())
    }
}
