//! 3074 Motes: its own download block. While it is on, 3074 Buffering and
//! Auto-resync count as off. Their settings are not touched, so they are back as
//! the user left them once it is off.

use std::time::{Duration, Instant};

use super::{capped, changed, Module};
use crate::command::{Config, ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

#[derive(Debug, Default)]
pub(super) struct Motes {
    since: Option<Instant>,
    auto_untick: Option<Duration>,
}

impl Module for Motes {
    fn id(&self) -> ModuleId {
        ModuleId::Motes
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Motes, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(Switch::Motes, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::Motes || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        changed(traffic, switch, on, reason);
        traffic.no_buffering = on;
    }

    fn configure(&mut self, config: &Config) {
        if let Config::Motes { auto_untick } = *config {
            self.auto_untick = auto_untick.map(capped);
        }
    }

    fn allow(&mut self, packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        self.since.is_none() || !packet.inbound
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.ends_at().is_some_and(|end| now >= end) {
            self.set(Switch::Motes, false, Reason::TimedOut, traffic, now);
        }
    }

    fn ends_at(&self) -> Option<Instant> {
        let (since, after) = self.since.zip(self.auto_untick)?;
        Some(since + after)
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.ends_at()
    }
}
