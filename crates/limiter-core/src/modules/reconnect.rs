//! Resets a TCP connection once: 30K Reconnect (`ReconnectModule`) and 7500
//! Reset.

use std::time::{Duration, Instant};

use super::Module;
use crate::command::{ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

/// Connections with traffic this recent are reset.
const RECENT: Duration = Duration::from_secs(10);
/// How long the module shows as active.
const SHOWN: Duration = Duration::from_millis(150);

#[derive(Debug)]
pub(super) struct Reconnect {
    id: ModuleId,
    since: Option<Instant>,
}

impl Reconnect {
    pub fn new(id: ModuleId) -> Self {
        Self { id, since: None }
    }
}

impl Module for Reconnect {
    fn id(&self) -> ModuleId {
        self.id
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        Vec::new()
    }

    fn disable(&mut self, _traffic: &mut Traffic, _now: Instant) {
        self.since = None;
    }

    fn set(&mut self, _: Switch, _: bool, _: Reason, _: &mut Traffic, _: Instant) {}

    fn trigger(&mut self, traffic: &mut Traffic, now: Instant) {
        self.since = Some(now);
        for remote in traffic.recent(RECENT, now) {
            traffic.reset(remote, now);
            if self.id == ModuleId::Reset7500 {
                // They belong to the old connection. Keeping them would stop
                // 7500 from holding the first message of the new one.
                traffic.drop_segments(remote);
            }
        }
    }

    fn allow(&mut self, _packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        true
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self
            .deadline(traffic)
            .is_some_and(|deadline| now >= deadline)
        {
            self.since = None;
        }
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.since.map(|since| since + SHOWN)
    }
}
