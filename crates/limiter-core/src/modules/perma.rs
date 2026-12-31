//! 3074 Perma: blocks both directions and keeps nothing.
//!
//! It is asked before the resync logic, so that reconnections do not get
//! through, and packets that others hold are not sent while it is on.

use std::time::Instant;

use super::{changed, Module};
use crate::command::{ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

#[derive(Debug, Default)]
pub(super) struct Perma {
    since: Option<Instant>,
}

impl Module for Perma {
    fn id(&self) -> ModuleId {
        ModuleId::Perma
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Perma, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(Switch::Perma, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::Perma || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        changed(traffic, switch, on, reason);
        traffic.sealed = on;
    }

    fn allow(&mut self, _packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        self.since.is_none()
    }

    fn before_resync(&self) -> bool {
        true
    }
}
