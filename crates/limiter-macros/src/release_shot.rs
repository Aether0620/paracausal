//! 7500 Release Shot: fires a shot right as 7500 releases.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{
    after, Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Port, Status,
};

const HOLD_7500: Module = Module::Block(Port::P7500, Direction::Down);
const UL_3074: Module = Module::Block(Port::P3074, Direction::Up);

/// 7500 Release Shot settings. The defaults are BobLimt's fixed times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseShotConfig {
    /// The button that shoots.
    pub shot: Input,
    /// Time from blocking 3074 upload to the shot.
    pub before_shot: Duration,
    /// Time from the shot to unticking 7500.
    pub before_release: Duration,
    /// How long both are held after that.
    pub hold: Duration,
}

impl Default for ReleaseShotConfig {
    fn default() -> Self {
        Self {
            shot: Input::Mouse(MouseButton::Left),
            before_shot: Duration::from_millis(5),
            before_release: Duration::from_millis(5),
            hold: Duration::from_millis(500),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    Shoot { at: Instant },
    Untick { at: Instant },
    LetGo { at: Instant },
}

/// The 7500 Release Shot macro. It only runs while 7500 is ticked, and leaves
/// it unticked. Stopped before that point, it leaves 7500 as it was.
#[derive(Debug)]
pub struct ReleaseShot {
    core: Core,
    config: ReleaseShotConfig,
    step: Step,
}

impl ReleaseShot {
    /// Creates an idle macro.
    pub fn new(config: ReleaseShotConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            step: Step::Idle,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: ReleaseShotConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.step = Step::Idle;
        self.core.end(reason, text);
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        loop {
            match self.step {
                Step::Shoot { at } if now >= at => {
                    self.core.press(self.config.shot);
                    self.step = Step::Untick {
                        at: after(now, self.config.before_release),
                    };
                }
                Step::Untick { at } if now >= at => {
                    self.core.set_module_for_good(HOLD_7500, false);
                    self.step = Step::LetGo {
                        at: after(now, self.config.hold),
                    };
                }
                Step::LetGo { at } if now >= at => {
                    self.finish(EndReason::Completed, "7500 Release Shot done.");
                }
                _ => return self.core.take(),
            }
        }
    }
}

impl Macro for ReleaseShot {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
        if !self.core.module(HOLD_7500) {
            self.finish(EndReason::NotConfigured, "Tick 7500 first.");
            return self.core.take();
        }
        if self.core.focused() == Some(false) {
            // The shot would land in another window.
            self.finish(
                EndReason::FocusLost,
                "7500 Release Shot not run: Destiny is not in front.",
            );
            return self.core.take();
        }
        self.core.begin("7500 Release Shot");
        self.core.set_module(UL_3074, true);
        self.step = Step::Shoot {
            at: after(now, self.config.before_shot),
        };
        self.run(now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "7500 Release Shot cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, _now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "7500 Release Shot stopped: Destiny lost focus.",
            );
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        match self.step {
            Step::Idle => None,
            Step::Shoot { at } | Step::Untick { at } | Step::LetGo { at } => Some(at),
        }
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
