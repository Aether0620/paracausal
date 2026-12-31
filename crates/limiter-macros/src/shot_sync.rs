//! Shot Sync: an item swap turns 7500 on, and the next shot turns it off again
//! while briefly blocking 3074 and 27K upload.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{
    after, Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Port, SizeMatch,
    Status,
};

const HOLD_7500: Module = Module::Block(Port::P7500, Direction::Down);
const UL_3074: Module = Module::Block(Port::P3074, Direction::Up);
const UL_27K: Module = Module::Block(Port::P27K, Direction::Up);

/// Shot Sync settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotSyncConfig {
    /// Block 3074 upload. Skipped if it is already on.
    pub hold_3074_ul: bool,
    /// Block 27K upload. Skipped if it is already on.
    pub hold_27k_ul: bool,
    /// How long uploads stay blocked after the shot.
    pub ul_hold: Duration,
    /// Which outgoing 7500 packets count as an item swap.
    pub match_size: SizeMatch,
    /// Ignore swaps for this long after a shot and its upload hold.
    pub cooldown: Duration,
    /// The button that shoots.
    pub shot: Input,
    /// Longest wait for a shot while 7500 is held.
    pub max_hold: Duration,
    /// Disarms after this long.
    pub max_active: Duration,
}

impl Default for ShotSyncConfig {
    fn default() -> Self {
        Self {
            hold_3074_ul: true,
            hold_27k_ul: false,
            ul_hold: Duration::from_millis(150),
            match_size: SizeMatch::Any,
            cooldown: Duration::from_millis(1500),
            shot: Input::Mouse(MouseButton::Left),
            max_hold: Duration::from_secs(30),
            max_active: Duration::from_secs(30 * 60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    Armed,
    Holding { until: Instant },
    UploadHold { until: Instant },
}

/// The Shot Sync macro. It stays armed until cancelled.
#[derive(Debug)]
pub struct ShotSync {
    core: Core,
    config: ShotSyncConfig,
    step: Step,
    ignore_until: Option<Instant>,
    stop_at: Option<Instant>,
}

impl ShotSync {
    /// Creates a disarmed macro.
    pub fn new(config: ShotSyncConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            step: Step::Idle,
            ignore_until: None,
            stop_at: None,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while armed.
    pub fn configure(&mut self, config: ShotSyncConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.step = Step::Idle;
        self.ignore_until = None;
        self.stop_at = None;
        self.core.end(reason, text);
    }

    fn rearm(&mut self, now: Instant) {
        self.step = Step::Armed;
        self.ignore_until = Some(after(now, self.config.cooldown));
        self.core.say("Shot Sync armed");
    }

    fn swapped(&mut self, at: Instant, now: Instant) {
        // If 7500 is already on, it is not ours to release.
        if self.ignore_until.is_some_and(|until| at < until) || self.core.module(HOLD_7500) {
            return;
        }
        self.core.set_module(HOLD_7500, true);
        self.step = Step::Holding {
            until: after(now, self.config.max_hold),
        };
        self.core.say("Shot Sync: holding 7500 until you shoot");
    }

    fn shoot(&mut self, now: Instant) {
        // Uploads first, so that none gets out along with the release.
        if self.config.hold_3074_ul {
            self.core.set_module(UL_3074, true);
        }
        if self.config.hold_27k_ul {
            self.core.set_module(UL_27K, true);
        }
        self.core.restore(HOLD_7500);
        if !self.core.owns(UL_3074) && !self.core.owns(UL_27K) {
            self.rearm(now);
            return;
        }
        self.step = Step::UploadHold {
            until: after(now, self.config.ul_hold),
        };
        self.core.say("Shot Sync: holding uploads");
    }

    fn advance(&mut self, now: Instant) {
        if self.stop_at.is_some_and(|at| now >= at) {
            self.finish(EndReason::TimedOut, "Shot Sync off: time limit reached.");
        }
        match self.step {
            Step::Holding { until } if now >= until => {
                self.finish(EndReason::TimedOut, "Shot Sync off: no shot in time.");
            }
            Step::UploadHold { until } if now >= until => {
                self.core.restore(UL_3074);
                self.core.restore(UL_27K);
                self.rearm(now);
            }
            _ => {}
        }
    }
}

impl Macro for ShotSync {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.core.begin("Shot Sync armed");
            self.step = Step::Armed;
            self.stop_at = Some(after(now, self.config.max_active));
        }
        self.core.take()
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Shot Sync off.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(EndReason::FocusLost, "Shot Sync off: Destiny lost focus.");
            return self.core.take();
        }
        self.advance(now);
        match (event.clone(), self.step) {
            (
                Event::Packet {
                    port: Port::P7500,
                    direction: Direction::Up,
                    size,
                    at,
                },
                Step::Armed,
            ) if self.config.match_size.matches(size) => self.swapped(at, now),
            (
                Event::Input {
                    input, down: true, ..
                },
                Step::Holding { .. },
            ) if input == self.config.shot => {
                self.shoot(now);
                self.advance(now);
            }
            // 7500 was turned off by the user or by a connection reset.
            (Event::Module { module, on: false }, Step::Holding { .. }) if module == HOLD_7500 => {
                self.rearm(now);
            }
            _ => {}
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.advance(now);
        self.core.take()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let step = match self.step {
            Step::Idle | Step::Armed => None,
            Step::Holding { until } | Step::UploadHold { until } => Some(until),
        };
        [step, self.stop_at].into_iter().flatten().min()
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
