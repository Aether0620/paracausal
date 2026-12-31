//! Game pauser: freezes the game until the user turns it off. It takes no
//! breaks, has no time limit and ignores focus, so that the user can capture a
//! still frame from another window.

use std::time::Instant;

use crate::core::Core;
use crate::types::{Action, EndReason, Event, Macro, Status};

/// The game pauser. [`Macro::start`] freezes the game and [`Macro::cancel`]
/// resumes it, and so does [`set_pauser`](Self::set_pauser).
#[derive(Debug)]
pub struct Throttle {
    core: Core,
    pauser: bool,
}

impl Default for Throttle {
    fn default() -> Self {
        Self::new()
    }
}

impl Throttle {
    /// Creates it with the pauser off.
    pub fn new() -> Self {
        Self {
            core: Core::new(),
            pauser: false,
        }
    }

    /// Whether the pauser is on.
    pub fn pauser(&self) -> bool {
        self.pauser
    }

    /// Turns the pauser on or off.
    pub fn set_pauser(&mut self, on: bool, _now: Instant) -> Vec<Action> {
        if on && !self.pauser {
            self.pauser = true;
            self.core.begin("Game paused");
            self.core.suspend();
        } else if !on {
            self.finish(EndReason::Completed);
        }
        self.core.take()
    }

    fn finish(&mut self, reason: EndReason) {
        if std::mem::take(&mut self.pauser) {
            self.core.end(reason, "Game running normally.");
        }
    }
}

impl Macro for Throttle {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        self.set_pauser(true, now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        self.finish(EndReason::Cancelled);
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, _now: Instant) -> Vec<Action> {
        // Losing focus changes nothing.
        self.core.observe(event);
        self.core.take()
    }

    fn poll(&mut self, _now: Instant) -> Vec<Action> {
        self.core.take()
    }

    fn next_deadline(&self) -> Option<Instant> {
        None
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
