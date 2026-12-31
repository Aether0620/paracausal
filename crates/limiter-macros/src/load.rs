//! Load Manipulation: holds a load for a set time.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{after, Action, EndReason, Event, Macro, Module, Status};

/// How a load is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadMethod {
    /// Suspend the game process. Not what BobLimt does.
    SuspendGame,
    /// Delay incoming 30K traffic and leave the game running, as BobLimt does.
    Hold30K,
}

/// Load Manipulation settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadConfig {
    /// How the load is held.
    pub method: LoadMethod,
    /// How long each hold lasts. With [`LoadMethod::Hold30K`] this is how long
    /// packets are delayed; the last ones arrive the length of that delay later.
    pub duration: Duration,
    /// Run on every load.
    pub auto_on_load: bool,
    /// Switch [`Module::PassKeepalives`] on during the hold.
    pub let_keepalives_through: bool,
}

impl Default for LoadConfig {
    fn default() -> Self {
        Self {
            method: LoadMethod::Hold30K,
            duration: Duration::from_secs(3),
            auto_on_load: false,
            let_keepalives_through: false,
        }
    }
}

/// The Load Manipulation macro.
#[derive(Debug)]
pub struct LoadManipulation {
    core: Core,
    config: LoadConfig,
    until: Option<Instant>,
}

impl LoadManipulation {
    /// Creates an idle macro.
    pub fn new(config: LoadConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            until: None,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: LoadConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.until = None;
        self.core.end(reason, text);
    }
}

impl Macro for LoadManipulation {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
        self.core.begin("Holding the load");
        self.until = Some(after(now, self.config.duration));
        if self.config.let_keepalives_through {
            self.core.set_module(Module::PassKeepalives, true);
        }
        match self.config.method {
            LoadMethod::SuspendGame => self.core.suspend(),
            LoadMethod::Hold30K => self.core.set_module(Module::LoadHold, true),
        }
        self.core.take()
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Load Manipulation cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "Load Manipulation stopped: Destiny lost focus.",
            );
        }
        if *event == Event::LoadingStarted && self.config.auto_on_load {
            return self.start(now);
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        if self.until.is_some_and(|until| now >= until) {
            self.finish(EndReason::Completed, "Load Manipulation done.");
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
