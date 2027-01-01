//! What the UI thread and the controller thread share.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::SystemTime;

use crossbeam_channel::Sender;
use limiter_model::{AppEvent, AppSnapshot, RealWindow, ScreenRect, UiCommand, WindowNumbers};
use limiter_platform::hotkeys::HeldKeys;
use limiter_platform::mouse_raw::RawMouse;
use limiter_platform::{frame, system};
use limiter_ui::{Backend, Waker};

use crate::world::Message;

/// From the controller to the UI. Every lock is only held for a moment.
#[derive(Default)]
pub struct Shared {
    snapshot: Mutex<Arc<AppSnapshot>>,
    events: Mutex<Vec<AppEvent>>,
    waker: Mutex<Option<Waker>>,
    /// Read by the overlay directly, without the controller.
    pub held: OnceLock<Arc<HeldKeys>>,
    mouse: Mutex<Option<RawMouse>>,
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

    /// Call after the held keys changed.
    pub fn keys_changed(&self) {
        let waker = lock(&self.waker).clone();
        if let Some(waker) = waker {
            waker.keys_changed();
        }
    }

    fn mouse_moved(&self) {
        let waker = lock(&self.waker).clone();
        if let Some(waker) = waker {
            waker.mouse_moved();
        }
    }

    /// Replaces the raw mouse watcher, of which there is only ever one.
    pub fn watch_raw_mouse(self: &Arc<Self>, movement: Option<bool>) -> std::io::Result<()> {
        // Dropped without the lock, since its thread may be in `mouse_moved`.
        let old = lock(&self.mouse).take();
        drop(old);
        if let Some(movement) = movement {
            let shared: Weak<Self> = Arc::downgrade(self);
            let mouse = RawMouse::start(movement, move || {
                if let Some(shared) = shared.upgrade() {
                    shared.mouse_moved();
                }
            })?;
            *lock(&self.mouse) = Some(mouse);
        }
        Ok(())
    }

    /// The names of the held keys, as `limiter-platform` names them.
    pub fn held_keys(&self) -> Vec<String> {
        let keys = self.held.get().into_iter().flat_map(|held| held.keys());
        keys.map(|key| key.name().into_owned()).collect()
    }

    fn drain_mouse(&self) -> (i32, i32, i32) {
        let movement = lock(&self.mouse).as_ref().map(RawMouse::drain);
        movement.map_or((0, 0, 0), |m| (m.dx, m.dy, m.wheel))
    }

    /// What the windows did since the last call, for the test log.
    pub fn window_numbers(&self) -> Vec<WindowNumbers> {
        let waker = lock(&self.waker).clone();
        waker.map_or_else(Vec::new, |waker| waker.window_numbers())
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

    fn held_keys(&self) -> Vec<String> {
        self.shared.held_keys()
    }

    fn drain_mouse(&self) -> (i32, i32, i32) {
        self.shared.drain_mouse()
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

    fn real_window(&self, window: isize) -> Option<RealWindow> {
        let real = frame::real(window)?;
        let (left, top, right, bottom) = real.place;
        Some(RealWindow {
            visible: real.visible,
            cloaked: real.cloaked,
            blank: real.blank,
            topmost: real.topmost,
            place: ScreenRect {
                x: left,
                y: top,
                width: right.abs_diff(left),
                height: bottom.abs_diff(top),
            },
        })
    }

    fn date(&self, time: SystemTime) -> Option<String> {
        Some(system::local_time_of(time)?.date_and_time())
    }
}
