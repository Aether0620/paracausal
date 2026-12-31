//! Activity, run and first input timers.
//!
//! Timers hold nothing in the game, so they keep going when it loses focus.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{after, Action, EndReason, Event, Input, Macro, Status};

/// Elapsed time that can be paused.
#[derive(Debug, Clone, Copy, Default)]
struct Clock {
    banked: Duration,
    since: Option<Instant>,
}

impl Clock {
    fn started(now: Instant) -> Self {
        Self {
            banked: Duration::ZERO,
            since: Some(now),
        }
    }

    fn elapsed(&self, now: Instant) -> Duration {
        let running = self
            .since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        self.banked.saturating_add(running)
    }

    fn pause(&mut self, now: Instant) {
        self.banked = self.elapsed(now);
        self.since = None;
    }

    fn resume(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }
}

/// Time in the current activity. Restarts on each new instance connection.
#[derive(Debug)]
pub struct ActivityTimer {
    core: Core,
    clock: Clock,
}

impl Default for ActivityTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivityTimer {
    /// Creates a stopped timer.
    pub fn new() -> Self {
        Self {
            core: Core::new(),
            clock: Clock::default(),
        }
    }

    /// Time in the activity, or the final time once stopped.
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.clock.elapsed(now)
    }

    fn restart(&mut self, now: Instant) {
        self.clock = Clock::started(now);
        self.core.begin("Activity timer running");
    }
}

impl Macro for ActivityTimer {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.restart(now);
        }
        self.core.take()
    }

    fn cancel(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.clock.pause(now);
            self.core
                .end(EndReason::Cancelled, "Activity timer stopped.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if *event == Event::NewInstance {
            self.restart(now);
        }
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

/// A finished run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    /// The activity that was timed.
    pub activity: String,
    /// The run's time.
    pub time: Duration,
    /// The best time before this run.
    pub previous_best: Option<Duration>,
    /// Whether this run beat it, or was the first.
    pub new_best: bool,
}

/// Times runs and keeps a personal best per activity.
///
/// Only [`finish`](Self::finish) records a time. Cancelling, or starting again
/// on a new instance connection, discards the unfinished run.
#[derive(Debug)]
pub struct RunTimer {
    core: Core,
    clock: Clock,
    auto_start: bool,
    activity: String,
    bests: BTreeMap<String, Duration>,
}

impl RunTimer {
    /// Creates a stopped timer from saved personal bests. With `auto_start`, a
    /// new instance connection starts a new run.
    pub fn new(auto_start: bool, bests: BTreeMap<String, Duration>) -> Self {
        Self {
            core: Core::new(),
            clock: Clock::default(),
            auto_start,
            activity: String::new(),
            bests,
        }
    }

    /// Sets the activity that the current and later runs count for.
    pub fn set_activity(&mut self, activity: impl Into<String>) {
        self.activity = activity.into();
    }

    /// Personal bests by activity, for saving.
    pub fn bests(&self) -> &BTreeMap<String, Duration> {
        &self.bests
    }

    /// Time of the current or last run.
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.clock.elapsed(now)
    }

    /// Ends the run and updates the personal best. `None` if no run is going.
    pub fn finish(&mut self, now: Instant) -> Option<RunResult> {
        if !self.core.running() {
            return None;
        }
        self.clock.pause(now);
        let time = self.clock.banked;
        let previous_best = self.bests.get(&self.activity).copied();
        let new_best = previous_best.is_none_or(|best| time < best);
        if new_best {
            self.bests.insert(self.activity.clone(), time);
        }
        self.core.end(
            EndReason::Completed,
            if new_best {
                "Run finished: new personal best."
            } else {
                "Run finished."
            },
        );
        Some(RunResult {
            activity: self.activity.clone(),
            time,
            previous_best,
            new_best,
        })
    }

    fn restart(&mut self, now: Instant) {
        self.clock = Clock::started(now);
        self.core.begin("Run timer running");
    }
}

impl Macro for RunTimer {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.restart(now);
        }
        self.core.take()
    }

    fn cancel(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.clock.pause(now);
            self.core.end(EndReason::Cancelled, "Run discarded.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if *event == Event::NewInstance && self.auto_start {
            self.restart(now);
        }
        self.core.take()
    }

    /// Returns the status text queued by [`RunTimer::finish`], if any.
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

/// First input timer settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstInputConfig {
    /// Inputs that never start the timer. List the Arm, Pause and Reset binds.
    pub ignored: Vec<Input>,
    /// Disarms if there is no input for this long.
    pub arm_timeout: Duration,
}

impl Default for FirstInputConfig {
    fn default() -> Self {
        Self {
            ignored: Vec::new(),
            arm_timeout: Duration::from_secs(10 * 60),
        }
    }
}

/// What the first input timer is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FirstInputState {
    /// Not armed, showing zero.
    Off,
    /// Waiting for the first input.
    Armed,
    /// Counting.
    Running,
    /// Paused, keeping its time.
    Paused,
}

/// Speedrun timer that starts on the first input after it is armed.
///
/// [`Macro::start`] arms it and [`Macro::cancel`] resets it.
#[derive(Debug)]
pub struct FirstInputTimer {
    core: Core,
    config: FirstInputConfig,
    state: FirstInputState,
    clock: Clock,
    armed_until: Option<Instant>,
    held: BTreeSet<Input>,
}

impl FirstInputTimer {
    /// Creates a timer that is off.
    pub fn new(config: FirstInputConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            state: FirstInputState::Off,
            clock: Clock::default(),
            armed_until: None,
            held: BTreeSet::new(),
        }
    }

    /// Current state.
    pub fn state(&self) -> FirstInputState {
        self.state
    }

    /// Time shown.
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.clock.elapsed(now)
    }

    /// Pauses a running timer or resumes a paused one.
    pub fn toggle_pause(&mut self, now: Instant) -> Vec<Action> {
        match self.state {
            FirstInputState::Running => {
                self.clock.pause(now);
                self.state = FirstInputState::Paused;
                self.core.say("First input timer paused");
            }
            FirstInputState::Paused => {
                self.clock.resume(now);
                self.state = FirstInputState::Running;
                self.core.say("First input timer running");
            }
            FirstInputState::Off | FirstInputState::Armed => {}
        }
        self.core.take()
    }

    fn reset(&mut self, reason: EndReason, text: &str) {
        self.state = FirstInputState::Off;
        self.clock = Clock::default();
        self.armed_until = None;
        self.core.end(reason, text);
    }
}

impl Macro for FirstInputTimer {
    /// Arms the timer at zero, also if it was already running.
    fn start(&mut self, now: Instant) -> Vec<Action> {
        self.clock = Clock::default();
        self.state = FirstInputState::Armed;
        self.armed_until = Some(after(now, self.config.arm_timeout));
        self.core.begin("First input timer armed");
        self.core.take()
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.reset(EndReason::Cancelled, "First input timer reset.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        self.core.observe(event);
        if let Event::Input { input, down, .. } = *event {
            // Key repeat of a key that was already held is not a new input.
            let fresh = if down {
                self.held.insert(input)
            } else {
                self.held.remove(&input);
                false
            };
            if fresh
                && self.state == FirstInputState::Armed
                && self.core.focused() != Some(false)
                && !self.config.ignored.contains(&input)
            {
                self.state = FirstInputState::Running;
                self.armed_until = None;
                self.clock = Clock::started(now);
                self.core.say("First input timer running");
            }
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        if self.armed_until.is_some_and(|until| now >= until) {
            self.reset(EndReason::TimedOut, "First input timer disarmed: no input.");
        }
        self.core.take()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.armed_until
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
