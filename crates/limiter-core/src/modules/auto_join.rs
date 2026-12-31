//! Auto Join: holds inbound 30K data from a start packet, or right away, until
//! some time after an end packet.

use std::time::{Duration, Instant};

use super::{capped, changed, Module, KEEPALIVE};
use crate::command::{Config, Event, ModuleId, NearSize, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::{Release, Traffic};

#[derive(Debug, Default)]
pub(super) struct AutoJoin {
    since: Option<Instant>,
    /// False while it waits for the start packet.
    holding: bool,
    /// Set once the end packet has arrived.
    end: Option<Instant>,
    start_size: Option<NearSize>,
    end_size: Option<NearSize>,
    untick_delay: Duration,
}

impl Module for AutoJoin {
    fn id(&self) -> ModuleId {
        ModuleId::AutoJoin
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::AutoJoin, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(
            Switch::AutoJoin,
            false,
            Reason::ModuleDisabled,
            traffic,
            now,
        );
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::AutoJoin || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        changed(traffic, switch, on, reason);
        self.end = None;
        self.holding = on && self.start_size.is_none();
        if !on {
            traffic.release_claims(ModuleId::AutoJoin, Release::Send, now);
        }
    }

    fn configure(&mut self, config: &Config) {
        if let Config::AutoJoin {
            start,
            end,
            untick_delay,
        } = *config
        {
            self.start_size = start;
            self.end_size = end;
            self.untick_delay = capped(untick_delay);
        }
    }

    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool {
        let ignored = packet.is_empty() || packet.len() == KEEPALIVE;
        if self.since.is_none() || !packet.inbound || ignored {
            return true;
        }
        let remote = packet.remote;
        let is = |size: Option<NearSize>| size.is_some_and(|size| size.matches(packet.len()));
        if !self.holding {
            if is(self.start_size) {
                self.holding = true;
                traffic.event(Event::AutoJoinStarted { remote });
            }
            // The start packet itself goes through.
            return true;
        }
        if self.end.is_none() && is(self.end_size) {
            traffic.event(Event::AutoJoinEnding { remote });
            if self.untick_delay.is_zero() {
                self.set(Switch::AutoJoin, false, Reason::Finished, traffic, now);
                return true;
            }
            self.end = Some(now + self.untick_delay);
        }
        false
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.end.is_some_and(|end| now >= end) {
            self.set(Switch::AutoJoin, false, Reason::Finished, traffic, now);
        }
    }

    fn ends_at(&self) -> Option<Instant> {
        self.end
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.end
    }
}
