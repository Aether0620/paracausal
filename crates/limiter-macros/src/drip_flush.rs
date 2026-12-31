//! Drip Flush: slows 3074 upload and sends it all shortly after each item swap.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{
    after, Action, Direction, EndReason, Event, Macro, Module, Port, SizeMatch, Status,
};

const SLOW_UL: Module = Module::Slow(Port::P3074, Direction::Up);

/// The flush delay that a setting of 0 stands for.
const ZERO_MEANS: Duration = Duration::from_millis(2000);

/// Flushes that can be waiting at once. Later swaps are then covered by the
/// slowed packets draining by themselves.
const MAX_PENDING: usize = 32;

/// Drip Flush settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DripFlushConfig {
    /// Time from a swap to its flush. 0 means 2000 ms.
    pub flush_delay: Duration,
    /// Which outgoing 7500 packets count as an item swap.
    pub match_size: SizeMatch,
    /// Turns off after this long.
    pub max_active: Duration,
}

impl Default for DripFlushConfig {
    fn default() -> Self {
        Self {
            flush_delay: ZERO_MEANS,
            match_size: SizeMatch::Any,
            max_active: Duration::from_secs(30 * 60),
        }
    }
}

/// The Drip Flush macro. It runs until cancelled.
#[derive(Debug)]
pub struct DripFlush {
    core: Core,
    config: DripFlushConfig,
    pending: VecDeque<Instant>,
    stop_at: Option<Instant>,
}

impl DripFlush {
    /// Creates a disarmed macro.
    pub fn new(config: DripFlushConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            pending: VecDeque::new(),
            stop_at: None,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while armed.
    pub fn configure(&mut self, config: DripFlushConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.pending.clear();
        self.stop_at = None;
        self.core.end(reason, text);
    }

    fn advance(&mut self, now: Instant) {
        if self.stop_at.is_some_and(|at| now >= at) {
            self.finish(EndReason::TimedOut, "Drip Flush off: time limit reached.");
        }
        let waiting = self.pending.len();
        self.pending.retain(|due| now < *due);
        if self.pending.len() < waiting {
            self.core.push(Action::FlushPort {
                port: Port::P3074,
                direction: Direction::Up,
            });
        }
    }

    fn swapped(&mut self, at: Instant) {
        if self.pending.len() >= MAX_PENDING {
            return;
        }
        let delay = if self.config.flush_delay.is_zero() {
            ZERO_MEANS
        } else {
            self.config.flush_delay
        };
        self.pending.push_back(after(at, delay));
    }
}

impl Macro for DripFlush {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.core.begin("Drip Flush armed");
            self.stop_at = Some(after(now, self.config.max_active));
            self.core.set_module(SLOW_UL, true);
        }
        self.core.take()
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Drip Flush off.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(EndReason::FocusLost, "Drip Flush off: Destiny lost focus.");
        }
        if self.core.running() {
            match *event {
                Event::Packet {
                    port: Port::P7500,
                    direction: Direction::Up,
                    size,
                    at,
                } if self.config.match_size.matches(size) => self.swapped(at),
                Event::Module { module, on: false } if module == SLOW_UL => {
                    self.finish(
                        EndReason::Cancelled,
                        "Drip Flush off: 3074 UL Slow was turned off.",
                    );
                }
                _ => {}
            }
        }
        self.advance(now);
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.advance(now);
        self.core.take()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.pending.iter().copied().chain(self.stop_at).min()
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
