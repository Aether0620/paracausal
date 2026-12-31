//! Records click points: hover a spot in game and press the capture key.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::swaps::SLOT_COUNT;
use crate::types::{after, Action, EndReason, Event, Input, Macro, MouseButton, Point, Status};

/// What a captured point is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptureTarget {
    /// Loadout slot 1-20.
    Slot(u8),
    /// The swap watch point.
    WatchPoint,
}

/// What to capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptureRequest {
    /// One point, taken with the capture key.
    One(CaptureTarget),
    /// All 20 slots: press the start chord, then click each slot in order.
    AllSlots,
}

/// Capture keys and time limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureConfig {
    /// Takes a single point.
    pub capture_key: Input,
    /// Starts capturing all slots, together with one of `start_modifiers`.
    pub start_key: Input,
    /// Any one of these must be held; empty means none is needed.
    pub start_modifiers: Vec<Input>,
    /// Gives up after this long without progress.
    pub timeout: Duration,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            capture_key: Input::Key(0x71), // F2
            start_key: Input::Key(0x30),   // 0
            // Shift, left Shift, right Shift
            start_modifiers: vec![Input::Key(0x10), Input::Key(0xA0), Input::Key(0xA1)],
            timeout: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    One(CaptureTarget),
    Ready,
    Clicking(u8),
}

/// Waits for the user to point at a spot and stores its position.
#[derive(Debug)]
pub struct Capture {
    core: Core,
    config: CaptureConfig,
    request: CaptureRequest,
    step: Step,
    until: Option<Instant>,
    held: BTreeSet<Input>,
    captured: Vec<(CaptureTarget, Point)>,
}

impl Capture {
    /// Creates an idle capture.
    pub fn new(request: CaptureRequest, config: CaptureConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            request,
            step: Step::Idle,
            until: None,
            held: BTreeSet::new(),
            captured: Vec::new(),
        }
    }

    /// Chooses what the next start captures. Returns false while running.
    pub fn set_request(&mut self, request: CaptureRequest) -> bool {
        if self.core.running() {
            return false;
        }
        self.request = request;
        true
    }

    /// Points captured so far. Points taken before a cancel are kept.
    pub fn captured(&self) -> &[(CaptureTarget, Point)] {
        &self.captured
    }

    /// Removes and returns the captured points.
    pub fn take_captured(&mut self) -> Vec<(CaptureTarget, Point)> {
        std::mem::take(&mut self.captured)
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.step = Step::Idle;
        self.until = None;
        self.core.end(reason, text);
    }

    fn wait(&mut self, step: Step, text: String, now: Instant) {
        self.step = step;
        self.until = Some(after(now, self.config.timeout));
        self.core.say(text);
    }

    fn pressed(&mut self, input: Input, cursor: Point, now: Instant) {
        match self.step {
            Step::One(target) if input == self.config.capture_key => {
                self.captured.push((target, cursor));
                self.finish(EndReason::Completed, "Point captured.");
            }
            Step::Ready if input == self.config.start_key => {
                let modifiers = &self.config.start_modifiers;
                if modifiers.is_empty() || modifiers.iter().any(|key| self.held.contains(key)) {
                    self.wait(Step::Clicking(1), "Click slot 1.".into(), now);
                }
            }
            Step::Clicking(slot) if input == Input::Mouse(MouseButton::Left) => {
                self.captured.push((CaptureTarget::Slot(slot), cursor));
                if usize::from(slot) >= SLOT_COUNT {
                    self.finish(EndReason::Completed, "All slots captured.");
                } else {
                    let next = slot + 1;
                    self.wait(Step::Clicking(next), format!("Click slot {next}."), now);
                }
            }
            _ => {}
        }
    }
}

impl Macro for Capture {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
        self.captured.clear();
        let (step, text) = match self.request {
            CaptureRequest::One(CaptureTarget::Slot(slot))
                if !(1..=SLOT_COUNT).contains(&usize::from(slot)) =>
            {
                self.finish(EndReason::NotConfigured, "Loadout slots are 1 to 20.");
                return self.core.take();
            }
            CaptureRequest::One(target @ CaptureTarget::Slot(_)) => (
                Step::One(target),
                "Hover the game slot and press the capture key.",
            ),
            CaptureRequest::One(target @ CaptureTarget::WatchPoint) => (
                Step::One(target),
                "Hover the pixel to watch and press the capture key.",
            ),
            CaptureRequest::AllSlots => {
                (Step::Ready, "Press the start keys, then click each slot.")
            }
        };
        self.core.begin(text);
        self.wait(step, text.into(), now);
        self.core.take()
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Capture cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(EndReason::FocusLost, "Capture stopped: Destiny lost focus.");
        }
        if let Event::Input {
            input,
            down,
            cursor,
        } = *event
        {
            if !down {
                self.held.remove(&input);
            } else if self.held.insert(input) && self.core.focused() != Some(false) {
                self.pressed(input, cursor, now);
            }
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        if self.until.is_some_and(|until| now >= until) {
            self.finish(EndReason::TimedOut, "Capture timed out.");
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
