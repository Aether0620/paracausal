//! Super 30K and Infinite 30K: tell the server that this PC has no room for more
//! data, so that it stops sending. Nothing is held back.
//!
//! It overwrites the TCP window of every outbound 30K packet: 0 during a stall
//! and 1 in the pause between two stalls. The phase only moves on when a packet
//! goes out. Without it the packets carry their own window again, which the
//! server also asks for by itself while it is stalled.
//!
//! Infinite 30K is the same with fixed times. With both on, Super 30K comes last
//! and decides the window.

use std::time::{Duration, Instant};

use super::{capped, changed, Module};
use crate::command::{Config, ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

/// A pause ends after this many outbound packets.
const PAUSE_PACKETS: u32 = 3;
/// How much shorter than the setting each repeat stall is.
const STEP: Duration = Duration::from_secs(1);
/// Stalls do not get shorter than this.
const SHORTEST: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
enum Phase {
    /// Until the first packet after this moment.
    Stalled(Instant),
    /// With this many packets sent.
    Paused(u32),
}

#[derive(Debug)]
pub(super) struct Stalls {
    id: ModuleId,
    switch: Switch,
    /// Length of the first stall.
    stall: Duration,
    auto_untick: Option<Duration>,
    /// Since when it is on, and where it is.
    running: Option<(Instant, Phase)>,
}

impl Stalls {
    pub fn super_30k() -> Self {
        Self::new(ModuleId::Super30k, Switch::Super30k)
    }

    pub fn infinite() -> Self {
        Self::new(ModuleId::Infinite30k, Switch::Infinite30k)
    }

    fn new(id: ModuleId, switch: Switch) -> Self {
        Self {
            id,
            switch,
            stall: Duration::from_secs(15),
            auto_untick: None,
            running: None,
        }
    }
}

impl Module for Stalls {
    fn id(&self) -> ModuleId {
        self.id
    }

    fn active_since(&self) -> Option<Instant> {
        self.running.map(|(since, _)| since)
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(self.switch, self.running.is_some())]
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
        if switch != self.switch || self.running.is_some() == on {
            return;
        }
        let first = Phase::Stalled(now + self.stall.max(SHORTEST));
        self.running = on.then_some((now, first));
        changed(traffic, switch, on, reason);
    }

    fn configure(&mut self, config: &Config) {
        match *config {
            // Infinite 30K has no settings.
            Config::Super30k { stall, auto_untick } if self.id == ModuleId::Super30k => {
                self.stall = capped(stall);
                self.auto_untick = auto_untick.map(capped);
            }
            _ => {}
        }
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
            Phase::Paused(sent) if sent >= PAUSE_PACKETS => {
                Phase::Stalled(now + self.stall.saturating_sub(STEP).max(SHORTEST))
            }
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

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.ends_at().is_some_and(|end| now >= end) {
            self.set(self.switch, false, Reason::TimedOut, traffic, now);
        }
    }

    fn ends_at(&self) -> Option<Instant> {
        let (since, after) = self.active_since().zip(self.auto_untick)?;
        Some(since + after)
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.ends_at()
    }
}
