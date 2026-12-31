//! RON 30K: holds inbound data. The first packet of the trigger size makes it
//! send everything up to and including that packet. From then on it holds until
//! it is turned off, also if that size comes again.

use std::time::Instant;

use super::{changed, Module, KEEPALIVE};
use crate::command::{Config, Event, ModuleId, NearSize, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::{Release, Traffic};

#[derive(Debug)]
pub(super) struct Ron30k {
    since: Option<Instant>,
    trigger: Option<NearSize>,
    /// The trigger packet has come.
    triggered: bool,
}

impl Ron30k {
    pub fn new() -> Self {
        Self {
            since: None,
            triggered: false,
            trigger: Some(NearSize {
                size: 718,
                tolerance: 20,
            }),
        }
    }
}

impl Module for Ron30k {
    fn id(&self) -> ModuleId {
        ModuleId::Ron30k
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Ron30k, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(Switch::Ron30k, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::Ron30k || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        self.triggered = false;
        changed(traffic, switch, on, reason);
        if !on {
            traffic.release_claims(ModuleId::Ron30k, Release::Send, now);
        }
    }

    fn configure(&mut self, config: &Config) {
        if let Config::Ron30k { trigger } = *config {
            self.trigger = trigger;
        }
    }

    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool {
        let ignored = packet.is_empty() || packet.len() == KEEPALIVE;
        if self.since.is_none() || !packet.inbound || ignored {
            return true;
        }
        let matches = self
            .trigger
            .is_some_and(|trigger| trigger.matches(packet.len()));
        let first = matches && !self.triggered;
        if first {
            self.triggered = true;
            traffic.event(Event::Triggered {
                remote: packet.remote,
            });
            traffic.release_claims(ModuleId::Ron30k, Release::Send, now);
        }
        first
    }
}
