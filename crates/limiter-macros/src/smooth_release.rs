//! 7500 Smooth release: blocks 3074 upload for a moment as 7500 lets go.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{after, Action, Direction, EndReason, Event, Macro, Module, Port, Status};

const HOLD_7500: Module = Module::Block(Port::P7500, Direction::Down);
const UL_3074: Module = Module::Block(Port::P3074, Direction::Up);

/// How long 3074 upload stays blocked.
const HOLD: Duration = Duration::from_millis(750);

/// Smooth release settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SmoothReleaseConfig {
    /// Whether to do it at all. Off by default. When off, [`SmoothRelease::untick`]
    /// only unticks 7500.
    pub enabled: bool,
}

/// Unticks 7500 for the user. See [`SmoothRelease::untick`].
///
/// It counts as running only while it holds 3074 upload.
#[derive(Debug)]
pub struct SmoothRelease {
    core: Core,
    config: SmoothReleaseConfig,
    until: Option<Instant>,
}

impl SmoothRelease {
    /// Creates an idle macro.
    pub fn new(config: SmoothReleaseConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            until: None,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: SmoothReleaseConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    /// Unticks 7500. Call this instead of unticking it whenever the *user* does
    /// so. `right_held` is whether the right mouse button is down right now.
    ///
    /// If it is, 3074 upload is blocked just before that and let go 750 ms
    /// later. Not if 3074 upload is blocked already: then it stays as it is.
    pub fn untick(&mut self, right_held: bool, now: Instant) -> Vec<Action> {
        let applies = self.config.enabled && right_held && self.core.module(HOLD_7500);
        if applies && !self.core.running() && !self.core.module(UL_3074) {
            self.core.begin("7500 Smooth release");
            self.core.set_module(UL_3074, true);
            self.until = Some(after(now, HOLD));
        }
        if self.core.module(HOLD_7500) {
            self.core.set_module_for_good(HOLD_7500, false);
        } else {
            // Not known to be on, but the user must always be able to turn it off.
            self.core.push(Action::SetModule {
                module: HOLD_7500,
                on: false,
            });
        }
        self.core.take()
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.until = None;
        self.core.end(reason, text);
    }
}

impl Macro for SmoothRelease {
    /// The same as [`SmoothRelease::untick`] without the right mouse button.
    fn start(&mut self, now: Instant) -> Vec<Action> {
        self.untick(false, now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "7500 Smooth release cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, _now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "7500 Smooth release stopped: Destiny lost focus.",
            );
        } else if self.core.running() && !self.core.owns(UL_3074) {
            // Someone else switched 3074 upload, so it is theirs now.
            self.finish(EndReason::Completed, "7500 Smooth release done.");
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        if self.until.is_some_and(|until| now >= until) {
            self.finish(EndReason::Completed, "7500 Smooth release done.");
        }
        self.core.take()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.until
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
