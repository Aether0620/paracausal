//! 27K block (`PvpModule`).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::{changed, Module};
use crate::command::{Event, ModuleId, ModuleOption, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

/// How long a blocked packet is held if the block stays on.
const HOLD: Duration = Duration::from_secs(30 * 60);
/// Length of the outbound packet that starts a reconnection.
const RECONNECT_START: usize = 1300;
/// Longest time a reconnection is let through.
const BREATHE: Duration = Duration::from_secs(5);
/// Connections that started breathing this close together also stop together.
const SAME_START: Duration = Duration::from_millis(5);
/// Entries this old have long expired and only take up space.
const FORGET: Duration = Duration::from_secs(60);
/// Gap between released packets.
const FLUSH_GAP: Duration = Duration::from_millis(10);

#[derive(Debug)]
pub(super) struct Pvp {
    inbound: bool,
    outbound: bool,
    buffer: bool,
    auto_resync: bool,
    since: Option<Instant>,
    /// Connections being let through, with their start time.
    breathing: HashMap<SocketAddr, Instant>,
}

impl Pvp {
    pub fn new() -> Self {
        Self {
            inbound: false,
            outbound: false,
            buffer: true,
            auto_resync: true,
            since: None,
            breathing: HashMap::new(),
        }
    }

    fn stop_breathing(&mut self, started: Instant, traffic: &mut Traffic) {
        self.breathing.retain(|remote, other| {
            let apart = started
                .saturating_duration_since(*other)
                .max(other.saturating_duration_since(started));
            let keep = apart >= SAME_START;
            if !keep {
                traffic.event(Event::BreatheFinished { remote: *remote });
            }
            keep
        });
    }

    fn hold(&self, packet: &Packet, traffic: &mut Traffic, now: Instant) {
        if self.buffer {
            traffic.delay(ModuleId::Pvp, packet, HOLD, now);
        }
    }
}

impl Module for Pvp {
    fn id(&self) -> ModuleId {
        ModuleId::Pvp
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    /// Also with a switch that waits for the module to be enabled.
    fn needs_divert(&self) -> bool {
        self.since.is_some() || self.switches().iter().any(|(_, on)| *on)
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![
            (Switch::PvpInbound, self.inbound),
            (Switch::PvpOutbound, self.outbound),
        ]
    }

    /// Switches keep their state while the module is stopped.
    fn enable(&mut self, now: Instant) {
        if self.inbound || self.outbound {
            self.since = Some(now);
        }
    }

    /// The original left held packets queued for up to 30 minutes if another
    /// 27K module was still running. Here they are dropped.
    fn disable(&mut self, traffic: &mut Traffic, _now: Instant) {
        self.since = None;
        traffic.drop_held_by(ModuleId::Pvp);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        let state = match switch {
            Switch::PvpInbound => &mut self.inbound,
            Switch::PvpOutbound => &mut self.outbound,
            _ => return,
        };
        if *state == on {
            return;
        }
        *state = on;
        changed(traffic, switch, on, reason);
        if on && self.since.is_none() {
            self.since = Some(now);
            self.breathing.clear();
        } else if !self.inbound && !self.outbound {
            self.since = None;
            if self.buffer {
                for remote in traffic.recent(Duration::from_secs(5), now) {
                    traffic.flush_held_paced(ModuleId::Pvp, remote, FLUSH_GAP, now);
                }
            }
            // What Revive holds stays, unlike in the original.
            traffic.drop_held_by(ModuleId::Pvp);
        }
    }

    fn set_option(&mut self, option: ModuleOption, on: bool) {
        match option {
            ModuleOption::PvpBuffer => self.buffer = on,
            ModuleOption::PvpAutoResync => self.auto_resync = on,
            _ => {}
        }
    }

    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool {
        if self.since.is_none() {
            return true;
        }
        let remote = packet.remote;
        if traffic
            .connection(remote)
            .is_some_and(|connection| connection.is_read_only())
        {
            return true;
        }

        let length = packet.len();
        let blocked = if packet.inbound {
            self.inbound
        } else {
            self.outbound
        };
        if let Some(started) = self
            .breathing
            .get(&remote)
            .copied()
            .filter(|_| self.auto_resync)
        {
            let expired = now.saturating_duration_since(started) > BREATHE;
            let last = if packet.inbound {
                length > 1100 && length < 1300
            } else {
                length > 1175 && length < 1195
            };
            if expired || last {
                self.stop_breathing(started, traffic);
            }
            if !expired {
                // This looks inverted: the packet that ends the reconnection is
                // held when its direction is NOT blocked. Ported as written, to
                // be tested in game.
                if last && !blocked {
                    self.hold(packet, traffic, now);
                    return false;
                }
                return true;
            }
        }

        if !packet.inbound && length == RECONNECT_START {
            traffic.drop_held_for(remote);
            self.breathing
                .retain(|_, started| now.saturating_duration_since(*started) < FORGET);
            self.breathing.insert(remote, now);
            traffic.event(Event::BreatheStarted { remote });
            // The packet itself is still held if upload is blocked, as in the
            // original.
        }
        if blocked {
            self.hold(packet, traffic, now);
        }
        !blocked
    }
}
