//! Dialogue Skip: waits for a load's dialogue, then runs the Skip swap profile.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::finder::FoundSlots;
use crate::swaps::{SwapMacro, SwapProfile};
use crate::types::{
    after, Action, Direction, EndReason, Event, Macro, Module, Port, RunState, SampleArea,
    SizeMatch, Status,
};

/// How the dialogue is detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DialogueTrigger {
    /// The 30K load packet.
    Packet,
    /// The screen going black.
    Screen,
    /// Whichever comes first.
    Either,
}

/// Dialogue Skip settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogueConfig {
    /// Start by itself on a new instance connection.
    pub auto: bool,
    /// What to wait for.
    pub trigger: DialogueTrigger,
    /// Which incoming 30K packet is the marker. 114 bytes, as in BobLimt. When
    /// unset, `Packet` refuses to start and `Either` watches only the screen.
    pub load_packet: Option<SizeMatch>,
    /// After an automatic start, wait this long before watching. If Load
    /// Manipulation is holding the load, watching starts when it lets go
    /// instead.
    pub load_delay: Duration,
    /// How long to watch before giving up.
    pub watch_window: Duration,
    /// Wait between the trigger and the swap.
    pub trigger_delay: Duration,
    /// Bring the game to the front. When off, wait for the user to do it.
    pub auto_focus: bool,
    /// How long to wait for the game to be in front.
    pub focus_timeout: Duration,
    /// The screen is black when no channel's average is above this.
    pub black_level: u8,
    /// Black readings needed in a row, after one that was not black.
    pub black_samples: u32,
    /// Time between screen readings.
    pub sample_interval: Duration,
}

impl Default for DialogueConfig {
    fn default() -> Self {
        Self {
            auto: false,
            trigger: DialogueTrigger::Packet,
            load_packet: Some(SizeMatch::Near {
                size: 114,
                tolerance: 0,
            }),
            load_delay: Duration::from_millis(2000),
            watch_window: Duration::from_secs(20),
            trigger_delay: Duration::ZERO,
            auto_focus: false,
            focus_timeout: Duration::from_secs(5),
            black_level: 16,
            black_samples: 2,
            sample_interval: Duration::from_millis(16),
        }
    }
}

/// The Dialogue Skip macro.
#[derive(Debug)]
pub struct DialogueSkip {
    core: Core,
    config: DialogueConfig,
    swap: SwapMacro,
    /// Watching starts then. `None` once it has, or while a load is held.
    watch_from: Option<Instant>,
    /// Waiting for Load Manipulation to let go of the load.
    load_held: bool,
    /// The screen has not been black all along.
    seen_light: bool,
    /// The inner swap has taken over.
    swapping: bool,
    watch_until: Option<Instant>,
    focus_until: Option<Instant>,
    run_at: Option<Instant>,
    next_sample: Option<Instant>,
    black_seen: u32,
}

impl DialogueSkip {
    /// Creates an idle macro. Port settings in `skip_profile` are ignored: the
    /// Skip profile never holds ports.
    pub fn new(config: DialogueConfig, skip_profile: SwapProfile) -> Self {
        Self {
            core: Core::new(),
            config,
            swap: SwapMacro::nested(skip_profile.without_ports()),
            watch_from: None,
            load_held: false,
            seen_light: false,
            swapping: false,
            watch_until: None,
            focus_until: None,
            run_at: None,
            next_sample: None,
            black_seen: 0,
        }
    }

    /// The slots that the last swap found, as [`SwapMacro::take_found`].
    pub fn take_found(&mut self) -> Option<FoundSlots> {
        self.swap.take_found()
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: DialogueConfig, skip_profile: SwapProfile) -> bool {
        if self.core.running() || !self.swap.set_profile(skip_profile.without_ports()) {
            return false;
        }
        self.config = config;
        true
    }

    fn finish(&mut self, reason: EndReason, text: impl Into<String>) {
        self.swapping = false;
        self.watch_from = None;
        self.load_held = false;
        self.watch_until = None;
        self.focus_until = None;
        self.run_at = None;
        self.next_sample = None;
        self.core.end(reason, text);
    }

    fn in_front(&self) -> bool {
        self.core.focused() == Some(true)
    }

    fn waiting(&self) -> bool {
        self.core.running() && !self.swapping && !self.load_held && self.watch_from.is_none()
    }

    fn begin(&mut self, automatic: bool, now: Instant) {
        let by_packet = self.config.trigger != DialogueTrigger::Screen;
        let by_screen = self.config.trigger != DialogueTrigger::Packet;
        let problem = if by_packet && !by_screen && self.config.load_packet.is_none() {
            Some("Set the 30K load packet size first.".to_owned())
        } else {
            self.swap.profile().validate().err()
        };
        if let Some(problem) = problem {
            self.finish(EndReason::NotConfigured, problem);
            return;
        }
        self.core.begin("Waiting for the dialogue");
        self.watch_until = None;
        self.focus_until = None;
        self.run_at = None;
        self.next_sample = None;
        self.load_held = automatic && self.core.module(Module::LoadHold);
        self.watch_from = if self.load_held {
            None
        } else if automatic {
            Some(after(now, self.config.load_delay))
        } else {
            Some(now)
        };
        self.advance(now);
    }

    fn start_watching(&mut self, now: Instant) {
        self.watch_from = None;
        if !self.in_front() && self.config.auto_focus {
            self.core.push(Action::FocusGame);
        }
        self.focus_until = Some(after(now, self.config.focus_timeout));
        self.watch_until = Some(after(now, self.config.watch_window));
        self.black_seen = 0;
        self.seen_light = false;
        let by_screen = self.config.trigger != DialogueTrigger::Packet;
        self.next_sample = by_screen.then_some(now);
    }

    fn triggered(&mut self, text: &str, now: Instant) {
        if self.run_at.is_none() {
            self.run_at = Some(after(now, self.config.trigger_delay));
            self.watch_until = None;
            self.next_sample = None;
            self.core.say(text);
        }
    }

    /// Passes on the inner swap's actions and ends when it does.
    fn relay(&mut self, actions: Vec<Action>) {
        for action in actions {
            self.core.push(action);
        }
        if self.swapping && !self.swap.running() {
            let status = self.swap.status();
            if let RunState::Ended(reason) = status.state {
                self.finish(reason, format!("Dialogue Skip: {}", status.text));
            }
        }
    }

    fn advance(&mut self, now: Instant) {
        if !self.core.running() {
            return;
        }
        if self.swapping {
            let actions = self.swap.poll(now);
            self.relay(actions);
            return;
        }
        if self.watch_from.is_some_and(|at| now >= at) {
            self.start_watching(now);
        }
        if self.in_front() {
            self.focus_until = None;
        } else if self.focus_until.is_some_and(|until| now >= until) {
            self.finish(
                EndReason::TimedOut,
                "Dialogue Skip timed out: Destiny is not in front.",
            );
            return;
        }
        if self.in_front() && self.run_at.is_some_and(|at| now >= at) {
            self.run_at = None;
            self.swapping = true;
            let actions = self.swap.start(now);
            self.relay(actions);
            return;
        }
        if self.watch_until.is_some_and(|until| now >= until) {
            let missing = match (self.config.trigger, self.config.load_packet) {
                (DialogueTrigger::Packet, _) => "no 30K load packet",
                (DialogueTrigger::Either, Some(_)) => "no 30K load packet or black screen",
                _ => "no black screen",
            };
            let seconds = self.config.watch_window.as_secs_f32();
            self.finish(
                EndReason::TimedOut,
                format!("Dialogue Skip timed out: {missing} within {seconds:.0} s."),
            );
            return;
        }
        if self.in_front() && self.next_sample.is_some_and(|at| now >= at) {
            self.core.request_sample(SampleArea::GameWindow);
            let interval = self.config.sample_interval.max(Duration::from_millis(1));
            self.next_sample = Some(after(now, interval));
        }
    }
}

impl Macro for DialogueSkip {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.begin(false, now);
        }
        self.core.take()
    }

    fn cancel(&mut self, now: Instant) -> Vec<Action> {
        if self.swap.running() {
            let actions = self.swap.cancel(now);
            self.relay(actions);
        } else if self.core.running() {
            self.finish(EndReason::Cancelled, "Dialogue Skip cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        let was_in_front = self.in_front();
        // The inner swap always listens, so it knows focus and module states,
        // and it does its own clean-up when focus is lost.
        let actions = self.swap.on_event(event, now);
        self.relay(actions);
        // Until the game has been in front once, "not in front" is not a loss.
        if self.core.observe(event) && was_in_front {
            self.finish(
                EndReason::FocusLost,
                "Dialogue Skip stopped: Destiny lost focus.",
            );
        }

        match *event {
            // Another connection before the dialogue means another load.
            Event::NewInstance if self.config.auto && !self.swapping => self.begin(true, now),
            Event::Module {
                module: Module::LoadHold,
                on: false,
            } if self.load_held => {
                self.load_held = false;
                self.watch_from = Some(now);
            }
            Event::Packet {
                port: Port::P30K,
                direction: Direction::Down,
                size,
                ..
            } if self.waiting()
                && self.config.trigger != DialogueTrigger::Screen
                && self.config.load_packet.is_some_and(|m| m.matches(size)) =>
            {
                self.triggered("30K packet! Running swap", now);
            }
            Event::PixelSample { id, color }
                if self.waiting() && self.next_sample.is_some() && self.core.accept_sample(id) =>
            {
                if color.peak() <= self.config.black_level {
                    self.black_seen = self.black_seen.saturating_add(u32::from(self.seen_light));
                } else {
                    self.seen_light = true;
                    self.black_seen = 0;
                }
                if self.black_seen > 0 && self.black_seen >= self.config.black_samples {
                    self.triggered("Black screen! Running swap", now);
                }
            }
            _ => {}
        }
        self.advance(now);
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.advance(now);
        self.core.take()
    }

    fn next_deadline(&self) -> Option<Instant> {
        if self.swap.running() {
            return self.swap.next_deadline();
        }
        let in_front = self.in_front();
        [
            self.watch_from,
            self.watch_until,
            self.focus_until,
            self.run_at.filter(|_| in_front),
            self.next_sample.filter(|_| in_front),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn status(&self) -> Status {
        if self.swap.running() {
            self.swap.status()
        } else {
            self.core.status()
        }
    }
}
