//! The connection between the UI and the app.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use eframe::egui;
use limiter_model::{
    AppError, AppEvent, AppSnapshot, BungieState, DriverState, GameState, ScreenRect, UiCommand,
};

use crate::overlay::{crosshair_viewport, overlay_viewport, Shared};
use crate::pages::run::run_viewport;

/// Implemented by the app. Methods are called on the UI thread and must not
/// block.
pub trait Backend: Send + Sync + 'static {
    /// The latest state. Called on every frame, so keep it cheap.
    fn snapshot(&self) -> Arc<AppSnapshot>;
    /// Carry out something the user asked for.
    fn send(&self, command: UiCommand);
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
    /// Date and time on the user's clock, such as `31 Dec 2026, 14:05`.
    fn date(&self, _time: SystemTime) -> Option<String> {
        None
    }
}

/// State that decides more than what a single page shows.
type KeyState = (GameState, DriverState, bool, Vec<AppError>);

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
        let key_state = (
            snapshot.game,
            snapshot.driver.clone(),
            snapshot.admin,
            snapshot.errors.clone(),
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
        if important || self.live_page.load(Ordering::Relaxed) {
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
        } else {
            // Static pages only show slow details such as script names.
            self.ctx
                .request_repaint_after_for(Duration::from_secs(1), egui::ViewportId::ROOT);
        }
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
            self.ctx.request_repaint_of(run_viewport());
        }
        // A full-screen window that shows nothing must not be painted again and
        // again. Changed settings and edit mode wake these windows themselves.
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        if shared.overlay_needs_frame(snapshot) {
            self.ctx.request_repaint_of(overlay_viewport());
        }
        if important && shared.crosshair_needs_frame(snapshot) {
            self.ctx.request_repaint_of(crosshair_viewport());
        }
    }

    /// Call after queueing an event for [`Backend::take_events`].
    pub fn event_ready(&self) {
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}
