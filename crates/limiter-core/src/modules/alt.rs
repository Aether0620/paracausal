//! 3074 Alt and 27K Alt: a second block next to the main one. It keeps nothing.
//!
//! The main block is asked first, so with both on, packets are still kept for
//! its release.

use std::time::Instant;

use super::{changed, Module};
use crate::command::{ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

#[derive(Debug)]
pub(super) struct Alt {
    id: ModuleId,
    /// Outbound first.
    switches: [(Switch, bool); 2],
    since: Option<Instant>,
}

impl Alt {
    pub fn new(id: ModuleId, inbound: Switch, outbound: Switch) -> Self {
        Self {
            id,
            switches: [(outbound, false), (inbound, false)],
            since: None,
        }
    }
}

impl Module for Alt {
    fn id(&self) -> ModuleId {
        self.id
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        self.switches.to_vec()
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        for (switch, _) in self.switches {
            self.set(switch, false, Reason::ModuleDisabled, traffic, now);
        }
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        for (mine, state) in &mut self.switches {
            if *mine == switch && *state != on {
                *state = on;
                changed(traffic, switch, on, reason);
            }
        }
        if self.switches.iter().any(|(_, on)| *on) {
            self.since.get_or_insert(now);
        } else {
            self.since = None;
        }
    }

    fn allow(&mut self, packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        let [(_, outbound), (_, inbound)] = self.switches;
        !(if packet.inbound { inbound } else { outbound })
    }
}
