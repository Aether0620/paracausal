//! 3074 block and slow (`PveModule`).

use std::time::{Duration, Instant};

use super::{capped, changed, Module};
use crate::command::{Config, ModuleId, ModuleOption, Reason, Switch};
use crate::packet::Packet;
use crate::resync::RECONNECT_REQUEST;
use crate::traffic::Traffic;

/// How long a blocked packet is held if the block stays on.
const HOLD: Duration = Duration::from_secs(35);
/// Gap between slowed packets, unless configured.
const SPACING: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(super) struct Pve {
    inbound: bool,
    outbound: bool,
    slow_inbound: bool,
    slow_outbound: bool,
    buffer: bool,
    auto_resync: bool,
    spacing_inbound: Duration,
    spacing_outbound: Duration,
    since: Option<Instant>,
}

impl Pve {
    pub fn new() -> Self {
        Self {
            inbound: false,
            outbound: false,
            slow_inbound: false,
            slow_outbound: false,
            buffer: true,
            auto_resync: true,
            spacing_inbound: SPACING,
            spacing_outbound: SPACING,
            since: None,
        }
    }

    fn switch(&mut self, switch: Switch) -> Option<&mut bool> {
        match switch {
            Switch::PveInbound => Some(&mut self.inbound),
            Switch::PveOutbound => Some(&mut self.outbound),
            Switch::PveSlowInbound => Some(&mut self.slow_inbound),
            Switch::PveSlowOutbound => Some(&mut self.slow_outbound),
            _ => None,
        }
    }
}

fn opposite(switch: Switch) -> Switch {
    match switch {
        Switch::PveInbound => Switch::PveSlowInbound,
        Switch::PveSlowInbound => Switch::PveInbound,
        Switch::PveOutbound => Switch::PveSlowOutbound,
        _ => Switch::PveOutbound,
    }
}

impl Module for Pve {
    fn id(&self) -> ModuleId {
        ModuleId::Pve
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
            (Switch::PveInbound, self.inbound),
            (Switch::PveOutbound, self.outbound),
            (Switch::PveSlowInbound, self.slow_inbound),
            (Switch::PveSlowOutbound, self.slow_outbound),
        ]
    }

    /// Switches keep their state while the module is stopped. As in the
    /// original, slow upload on its own does not make it active again.
    fn enable(&mut self, now: Instant) {
        if self.inbound || self.outbound || self.slow_inbound {
            self.since = Some(now);
        }
    }

    fn disable(&mut self, traffic: &mut Traffic, _now: Instant) {
        self.since = None;
        traffic.drop_held_by(ModuleId::Pve);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        match self.switch(switch) {
            Some(state) if *state != on => *state = on,
            _ => return,
        }
        changed(traffic, switch, on, reason);
        if on {
            self.since.get_or_insert(now);
            let other = opposite(switch);
            if let Some(state) = self.switch(other).filter(|state| **state) {
                *state = false;
                changed(traffic, other, false, Reason::Replaced);
            }
        } else if !(self.inbound || self.outbound || self.slow_inbound || self.slow_outbound) {
            // Packets are only released once every switch is off. Until then
            // the ones already held go out when their time is up.
            self.since = None;
            if self.buffer && !traffic.no_buffering {
                traffic.flush_held_by(ModuleId::Pve, now);
            } else {
                traffic.drop_held_by(ModuleId::Pve);
            }
        }
    }

    fn set_option(&mut self, option: ModuleOption, on: bool) {
        match option {
            ModuleOption::PveBuffer => self.buffer = on,
            ModuleOption::PveAutoResync => self.auto_resync = on,
            _ => {}
        }
    }

    fn configure(&mut self, config: &Config) {
        if let Config::Slow3074 { inbound, outbound } = *config {
            self.spacing_inbound = capped(inbound);
            self.spacing_outbound = capped(outbound);
        }
    }

    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool {
        if self.since.is_none() {
            return true;
        }
        if !packet.inbound && packet.len() == RECONNECT_REQUEST {
            return false;
        }
        let (block, slow) = if packet.inbound {
            (self.inbound, self.slow_inbound)
        } else {
            (self.outbound, self.slow_outbound)
        };
        if block {
            if self.buffer && !traffic.no_buffering {
                traffic.delay(ModuleId::Pve, packet, HOLD, now);
            }
        } else if slow {
            let spacing = if packet.inbound {
                self.spacing_inbound
            } else {
                self.spacing_outbound
            };
            traffic.delay_after_last(ModuleId::Pve, packet, spacing, now);
        }
        !block && !slow
    }

    fn wants_resync(&self, traffic: &Traffic) -> bool {
        (self.auto_resync && !traffic.no_buffering) || self.slow_inbound || self.slow_outbound
    }
}
