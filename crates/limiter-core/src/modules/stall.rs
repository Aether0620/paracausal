//! 30K blocks that run on a clock: timed block and 4th Deploy. They alternate
//! between holding inbound data and letting it all go.

use std::time::{Duration, Instant};

use super::{capped, changed, Module, KEEPALIVE};
use crate::command::{Config, ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::{Release, Traffic};

/// Shortest phase, so that zero settings cannot spin.
const MIN_PHASE: Duration = Duration::from_millis(1);

/// The phases of one module.
#[derive(Debug, Clone, Copy)]
pub(super) enum Plan {
    Timed {
        hold: Duration,
    },
    Deploy {
        first: Duration,
        release: Duration,
        second: Duration,
    },
}

impl Plan {
    /// Length of a phase, or `None` after the last. Even phases hold.
    fn phase(self, number: u32) -> Option<Duration> {
        let time = match (self, number) {
            (Plan::Timed { hold }, 0) => hold,

            (Plan::Deploy { first, .. }, 0) => first,
            (Plan::Deploy { release, .. }, 1) => release,
            (Plan::Deploy { second, .. }, 2) => second,
            _ => return None,
        };
        Some(capped(time).max(MIN_PHASE))
    }
}

#[derive(Debug)]
pub(super) struct Stall {
    id: ModuleId,
    switch: Switch,
    plan: Plan,
    since: Option<Instant>,
    phase: u32,
    /// End of the current phase.
    until: Option<Instant>,
}

impl Stall {
    pub fn new(id: ModuleId, switch: Switch, plan: Plan) -> Self {
        Self {
            id,
            switch,
            plan,
            since: None,
            phase: 0,
            until: None,
        }
    }
}

impl Module for Stall {
    fn id(&self) -> ModuleId {
        self.id
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(self.switch, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(self.switch, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != self.switch || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        changed(traffic, switch, on, reason);
        self.phase = 0;
        self.until = self.plan.phase(0).filter(|_| on).map(|time| now + time);
        if !on {
            traffic.release_claims(self.id, Release::Send, now);
        }
    }

    fn configure(&mut self, config: &Config) {
        self.plan = match (self.plan, *config) {
            (Plan::Timed { .. }, Config::Timed30k { hold }) => Plan::Timed { hold },

            (
                Plan::Deploy { .. },
                Config::Deploy30k {
                    first,
                    release,
                    second,
                },
            ) => Plan::Deploy {
                first,
                release,
                second,
            },
            (plan, _) => plan,
        };
    }

    fn allow(&mut self, packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        let holding = self.since.is_some() && self.phase % 2 == 0;
        !holding || !packet.inbound || packet.is_empty() || packet.len() == KEEPALIVE
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.since.is_none() {
            return;
        }
        if self.until.is_some_and(|until| now >= until) {
            self.phase = self.phase.saturating_add(1);
            match self.plan.phase(self.phase) {
                Some(time) => {
                    self.until = Some(now + time);
                    if self.phase % 2 == 1 {
                        traffic.release_claims(self.id, Release::Send, now);
                    }
                }
                None => self.set(self.switch, false, Reason::Finished, traffic, now),
            }
        }
    }

    fn ends_at(&self) -> Option<Instant> {
        match self.plan {
            Plan::Timed { .. } => self.until,
            Plan::Deploy { .. } => {
                let rest = (self.phase + 1..3).filter_map(|n| self.plan.phase(n));
                Some(self.until? + rest.sum::<Duration>())
            }
        }
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.until
    }
}
