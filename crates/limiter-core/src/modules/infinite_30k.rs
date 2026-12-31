//! Infinite 30K: tells the server that this PC has no room for more data, so that
//! it stops sending. Nothing is held back.
//!
//! It overwrites the TCP window of every outbound 30K packet: 0 during a stall
//! and 1 in the pause between two stalls. The phase only moves on when a packet
//! goes out. Without it the packets carry their own window again, which the
//! server also asks for by itself while it is stalled.

use std::time::{Duration, Instant};

use super::{changed, Module};
use crate::command::{ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

/// A pause ends after this many outbound packets.
const PAUSE_PACKETS: u32 = 3;
const FIRST_STALL: Duration = Duration::from_secs(15);
const NEXT_STALLS: Duration = Duration::from_secs(14);

#[derive(Debug, Clone, Copy)]
enum Phase {
    /// Until the first packet after this moment.
    Stalled(Instant),
    /// With this many packets sent.
    Paused(u32),
}

#[derive(Debug, Default)]
pub(super) struct Infinite30k {
    /// Since when it is on, and where it is.
    running: Option<(Instant, Phase)>,
}

impl Module for Infinite30k {
    fn id(&self) -> ModuleId {
        ModuleId::Infinite30k
    }

    fn active_since(&self) -> Option<Instant> {
        self.running.map(|(since, _)| since)
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Infinite30k, self.running.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        let reason = Reason::ModuleDisabled;
        self.set(Switch::Infinite30k, false, reason, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::Infinite30k || self.running.is_some() == on {
            return;
        }
        self.running = on.then_some((now, Phase::Stalled(now + FIRST_STALL)));
        changed(traffic, switch, on, reason);
    }

    fn allow(&mut self, _packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        true
    }

    fn edit(&mut self, packet: &mut Packet, now: Instant) {
        let Some((_, phase)) = &mut self.running else {
            return;
        };
        if packet.inbound {
            return;
        }
        *phase = match *phase {
            Phase::Stalled(until) if now > until => Phase::Paused(0),
            Phase::Paused(sent) if sent >= PAUSE_PACKETS => Phase::Stalled(now + NEXT_STALLS),
            same => same,
        };
        match phase {
            Phase::Stalled(_) => packet.set_window(0),
            Phase::Paused(sent) => {
                *sent += 1;
                packet.set_window(1);
            }
        }
    }
}
