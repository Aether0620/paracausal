//! 30K Slow and the hold of Load Manipulation: both make each inbound data
//! packet a few seconds late, counted from when it arrived.
//!
//! Unticking them only stops new packets from being delayed. As in BobLimt, the
//! ones that wait still leave at their own time.

use std::time::{Duration, Instant};

use super::{capped, changed, is_keepalive, Module};
use crate::command::{Config, ModuleId, ModuleOption, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::{Release, Traffic};

/// How late each packet is, unless configured.
const DELAY: Duration = Duration::from_secs(6);

#[derive(Debug)]
pub(super) struct Slow30k {
    id: ModuleId,
    switch: Switch,
    since: Option<Instant>,
    delay: Duration,
    pass_keepalives: bool,
}

impl Slow30k {
    /// 30K Slow.
    pub fn slow() -> Self {
        Self::new(ModuleId::Slow30k, Switch::Slow30k, true)
    }

    /// The hold of Load Manipulation. It is separate, so that neither ends the
    /// other.
    pub fn load() -> Self {
        Self::new(ModuleId::LoadHold, Switch::LoadHold, false)
    }

    fn new(id: ModuleId, switch: Switch, pass_keepalives: bool) -> Self {
        Self {
            id,
            switch,
            since: None,
            delay: DELAY,
            pass_keepalives,
        }
    }
}

impl Module for Slow30k {
    fn id(&self) -> ModuleId {
        self.id
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(self.switch, self.since.is_some())]
    }

    /// Capturing may stop now, so nothing can be left waiting.
    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(self.switch, false, Reason::ModuleDisabled, traffic, now);
        traffic.release_claims(self.id, Release::Send, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch == self.switch && self.since.is_some() != on {
            self.since = on.then_some(now);
            changed(traffic, switch, on, reason);
        }
    }

    fn set_option(&mut self, option: ModuleOption, on: bool) {
        if option == ModuleOption::LoadKeepalives && self.id == ModuleId::LoadHold {
            self.pass_keepalives = on;
        }
    }

    fn configure(&mut self, config: &Config) {
        match (self.id, *config) {
            (ModuleId::Slow30k, Config::Slow30k { delay })
            | (ModuleId::LoadHold, Config::LoadHold { delay }) => self.delay = capped(delay),
            _ => {}
        }
    }

    fn allow(&mut self, packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        let keepalive = self.pass_keepalives && is_keepalive(packet);
        self.since.is_none() || !packet.inbound || packet.is_empty() || keepalive
    }

    fn delays(&self) -> bool {
        true
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.deadline(traffic).is_some_and(|due| now >= due) {
            if let Some(before) = now.checked_sub(self.delay) {
                traffic.release_claims_until(self.id, before, now);
            }
        }
    }

    fn deadline(&self, traffic: &Traffic) -> Option<Instant> {
        let oldest = traffic.oldest_claim(self.id)?;
        Some(oldest + self.delay)
    }
}
