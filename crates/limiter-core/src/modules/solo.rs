//! Solo 27K (`SoloModule`): blocks everything and keeps nothing.

use std::time::Instant;

use super::{changed, Module};
use crate::command::{ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

#[derive(Debug, Default)]
pub(super) struct Solo {
    since: Option<Instant>,
}

impl Module for Solo {
    fn id(&self) -> ModuleId {
        ModuleId::Solo
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Solo, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(Switch::Solo, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch == Switch::Solo && self.since.is_some() != on {
            self.since = on.then_some(now);
            changed(traffic, switch, on, reason);
        }
    }

    fn allow(&mut self, _packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        self.since.is_none()
    }
}
