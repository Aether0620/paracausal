//! GroundSkate: a fixed series of key presses.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::keys::GameKeys;
use crate::script::{Op, Script};
use crate::types::{Action, EndReason, Event, Input, Macro, Status};

/// How long each key is held, in ms. The game may only look once per frame, and would
/// not see a key that goes down and up between two frames.
const HOLD: u64 = 35;

/// GroundSkate settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundSkateConfig {
    /// Destiny's keys. Uses `jump`, `light_attack` and `air_dive`, and the weapon
    /// keys the options below need. A missing one is reported at the start.
    pub keys: GameKeys,
    /// Switch to the power weapon first. Off by default.
    pub swap_to_sword: bool,
    /// Switch to another weapon at the end. Off by default.
    pub swap_off_sword: bool,
    /// That weapon is the kinetic one, else the energy one. On by default.
    pub swap_off_to_kinetic: bool,
}

impl Default for GroundSkateConfig {
    fn default() -> Self {
        Self {
            keys: GameKeys::default(),
            swap_to_sword: false,
            swap_off_sword: false,
            swap_off_to_kinetic: true,
        }
    }
}

impl GroundSkateConfig {
    /// The key presses, or which key is missing.
    fn script(&self) -> Result<Script, String> {
        let key = |key: Option<Input>, name: &str| {
            key.ok_or_else(|| format!("GroundSkate needs Destiny's key for {name}."))
        };
        // When each key goes down, in ms.
        let mut presses = Vec::new();
        let mut start = 0;
        if self.swap_to_sword {
            presses.push((start, key(self.keys.power, "power weapon")?));
            start += 600;
        }
        let jump = key(self.keys.jump, "jump")?;
        presses.extend([
            (start, jump),
            (start + 10, key(self.keys.light_attack, "light attack")?),
            (start + 110, jump),
            (start + 120, key(self.keys.air_dive, "air dive")?),
        ]);
        if self.swap_off_sword {
            let weapon = if self.swap_off_to_kinetic {
                key(self.keys.kinetic, "kinetic weapon")?
            } else {
                key(self.keys.energy, "energy weapon")?
            };
            presses.push((start + 130, weapon));
        }
        // The holds overlap.
        let mut keys: Vec<(u64, Op)> = presses
            .into_iter()
            .flat_map(|(at, key)| [(at, Op::Press(key)), (at + HOLD, Op::Release(key))])
            .collect();
        keys.sort_by_key(|(at, _)| *at);
        let mut before = 0;
        let ops = keys.into_iter().flat_map(|(at, op)| {
            let wait = Duration::from_millis(at - std::mem::replace(&mut before, at));
            [Op::Wait(wait), op]
        });
        Ok(Script::new(ops))
    }
}

/// The GroundSkate macro. It touches no port. A start while it runs is ignored.
#[derive(Debug)]
pub struct GroundSkate {
    core: Core,
    config: GroundSkateConfig,
    script: Script,
}

impl GroundSkate {
    /// Creates an idle macro.
    pub fn new(config: GroundSkateConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            script: Script::default(),
        }
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: GroundSkateConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    fn finish(&mut self, reason: EndReason, text: impl Into<String>) {
        self.script = Script::default();
        self.core.end(reason, text);
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() && self.script.run(&mut self.core, now) {
            self.finish(EndReason::Completed, "GroundSkate done.");
        }
        self.core.take()
    }
}

impl Macro for GroundSkate {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
        match self.config.script() {
            Err(missing) => self.finish(EndReason::NotConfigured, missing),
            Ok(_) if self.core.focused() != Some(true) => self.finish(
                EndReason::FocusLost,
                "GroundSkate not run: Destiny is not in front.",
            ),
            Ok(script) => {
                self.script = script;
                self.core.begin("GroundSkate");
            }
        }
        self.run(now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "GroundSkate cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, _now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "GroundSkate stopped: Destiny lost focus.",
            );
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.script.deadline()
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
