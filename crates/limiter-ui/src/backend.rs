//! The connection between the UI and the app.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use eframe::egui;
use limiter_model::{
    AppError, AppEvent, AppSnapshot, BungieState, DriverState, GameState, ModuleId, RealWindow,
    ScreenRect, UiCommand, WindowNumbers,
};

use crate::overlay::Shared;
use crate::pages::run::run_viewport;
use crate::window::SOON;

/// Implemented by the app. Methods are called on the UI thread and must not
/// block.
pub trait Backend: Send + Sync + 'static {
    /// The latest state. Called on every frame, so keep it cheap.
    fn snapshot(&self) -> Arc<AppSnapshot>;
    /// Carry out something the user asked for.
    fn send(&self, command: UiCommand);
    /// The platform names of the keys and buttons held now, for the inputs
    /// overlay. Called often, from any thread. Never log them.
    fn held_keys(&self) -> Vec<String> {
        Vec::new()
    }
    /// The mouse movement, right and down, and the wheel since the last call.
    fn drain_mouse(&self) -> (i32, i32, i32) {
        (0, 0, 0)
    }
    /// Take all events since the last call, oldest first.
    fn take_events(&self) -> Vec<AppEvent>;
    /// Called once at startup. Use the waker to get changes on screen.
    fn set_waker(&self, waker: Waker);
    /// The screens without the taskbar, in pixels. Empty if it is not known.
    fn screens(&self) -> Vec<ScreenRect> {
        Vec::new()
    }
    /// Takes the border, shadow and rounded corners from the window of the
    /// calling thread that has this title. Whether it was found.
    fn remove_frame(&self, _title: &str) -> bool {
        true
    }
    /// The window of the calling thread that has this title. Another number
    /// means another window.
    fn window(&self, _title: &str) -> Option<isize> {
        None
    }
    /// Keeps this window off the screen although it counts as shown, or stops
    /// that. Whether it worked.
    fn cloak(&self, _window: isize, _on: bool) -> bool {
        false
    }
    /// What Windows says about this window now. Called from any thread.
    fn real_window(&self, _window: isize) -> Option<RealWindow> {
        None
    }
    /// Date and time on the user's clock, such as `31 Dec 2026, 14:05`.
    fn date(&self, _time: SystemTime) -> Option<String> {
        None
    }
}

/// State that decides more than what a single page shows, and what the user
/// waits for after a key or click.
type KeyState = (
    GameState,
    DriverState,
    bool,
    bool,
    Vec<AppError>,
    Vec<ModuleId>,
    (bool, bool, usize),
);

/// Shortest time between two frames of the main window because of live data.
pub(crate) const LIVE_GAP: Duration = Duration::from_millis(250);

/// Redraws the UI from any thread. The UI sleeps until it gets user input or
/// one of these calls.
#[derive(Clone)]
pub struct Waker {
    ctx: egui::Context,
    /// Weak, because the app that it belongs to holds the waker.
    shared: Weak<Shared>,
    /// The visible page shows live data.
    pub(crate) live_page: Arc<AtomicBool>,
    last_key_state: Arc<Mutex<KeyState>>,
    last_bungie: Arc<Mutex<Arc<BungieState>>>,
}

impl Waker {
    pub(crate) fn new(ctx: egui::Context, shared: Weak<Shared>) -> Self {
        Self {
            ctx,
            shared,
            live_page: Arc::default(),
            last_key_state: Arc::default(),
            last_bungie: Arc::default(),
        }
    }

    /// Call after publishing a new snapshot. Publish when something changed,
    /// at most about 10 times per second.
    pub fn snapshot_changed(&self, snapshot: &AppSnapshot) {
        let modules = snapshot.modules.iter().filter(|(_, m)| m.is_active());
        let key_state = (
            snapshot.game,
            snapshot.driver.clone(),
            snapshot.traffic_paused,
            snapshot.admin,
            snapshot.errors.clone(),
            modules.map(|(id, _)| *id).collect(),
            (
                snapshot.swap.is_some(),
                snapshot.slot_search.as_ref().is_some_and(|s| s.running),
                snapshot.macros.len(),
            ),
        );
        let important = {
            let mut last = self
                .last_key_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let changed = *last != key_state;
            *last = key_state;
            changed
        };
        let delay = if important {
            SOON
        } else if self.live_page.load(Ordering::Relaxed) {
            LIVE_GAP
        } else {
            // Static pages only show slow details such as script names.
            Duration::from_secs(1)
        };
        self.ctx
            .request_repaint_after_for(delay, egui::ViewportId::ROOT);
        let new_runs = {
            let mut last = self
                .last_bungie
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let changed = *last != snapshot.bungie;
            *last = snapshot.bungie.clone();
            changed
        };
        if new_runs {
            self.ctx.request_repaint_after_for(SOON, run_viewport());
        }
        if let Some(shared) = self.shared.upgrade() {
            shared.wake(&self.ctx, snapshot);
        }
    }

    /// Call when [`Backend::held_keys`] has changed, from any thread.
    pub fn keys_changed(&self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.wake_keys(&self.ctx);
        }
    }

    /// Call when [`Backend::drain_mouse`] has something again.
    pub fn mouse_moved(&self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.wake_mouse(&self.ctx);
        }
    }

    /// What each window did since the last call. For the test log.
    pub fn window_numbers(&self) -> Vec<WindowNumbers> {
        let shared = self.shared.upgrade();
        shared.map_or_else(Vec::new, |shared| shared.window_numbers())
    }

    /// Call after queueing an event for [`Backend::take_events`].
    pub fn event_ready(&self) {
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}
