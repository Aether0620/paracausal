//! One provider's engine.

use std::time::Instant;

use crate::command::{
    Action, Command, Event, ModuleId, ModuleSnapshot, PacketOutcome, Reason, Snapshot, Switch,
};
use crate::modules::{for_provider, Module};
use crate::packet::{Packet, RawPacket};
use crate::provider::ProviderId;
use crate::resync;
use crate::traffic::Traffic;
use crate::upload::Uploads;

#[derive(Debug)]
struct Slot {
    module: Box<dyn Module>,
    enabled: bool,
}

/// Decides what happens to one provider's packets.
///
/// Every method that takes the time returns actions to carry out in order.
#[derive(Debug)]
pub struct ProviderEngine {
    traffic: Traffic,
    slots: Vec<Slot>,
    /// Only for 30K.
    uploads: Uploads,
}

impl ProviderEngine {
    /// Creates an engine with every module disabled.
    pub fn new(provider: ProviderId) -> Self {
        Self::with_seed(provider, 0)
    }

    /// The same, with a seed for the random delays of the size filter. Equal
    /// seeds give equal delays.
    pub fn with_seed(provider: ProviderId, seed: u64) -> Self {
        let slots = for_provider(provider, seed)
            .into_iter()
            .map(|module| Slot {
                module,
                enabled: false,
            })
            .collect();
        Self {
            traffic: Traffic::new(provider),
            slots,
            uploads: Uploads::default(),
        }
    }

    /// The provider this engine is for.
    pub fn provider(&self) -> ProviderId {
        self.traffic.provider
    }

    /// Whether traffic has to be captured: a module is enabled, or released
    /// packets are still going out.
    pub fn wants_capture(&self) -> bool {
        self.any_enabled() || self.traffic.flushing()
    }

    /// Whether packets have to wait for a verdict. While this is false, every
    /// packet would pass at once and unchanged, and nothing else is sent, so
    /// that it is enough to show copies of the traffic to the engine.
    ///
    /// Only a command for which [`Self::command_needs_divert`] is true can turn
    /// this on.
    pub fn needs_divert(&self) -> bool {
        self.traffic.needs_divert()
            || self
                .slots
                .iter()
                .any(|slot| slot.enabled && slot.module.needs_divert())
    }

    /// Whether a command may act on packets, so that they have to wait for a
    /// verdict before it is carried out.
    pub fn command_needs_divert(&self, command: Command) -> bool {
        let slot = self
            .slots
            .iter()
            .find(|slot| Some(slot.module.id()) == command.module());
        let Some(slot) = slot else {
            return false;
        };
        match command {
            // Some modules keep their switches while they are disabled.
            Command::Enable(_, on) => on && slot.module.needs_divert(),
            // On its own the rate limit does nothing.
            Command::Set(Switch::RateLimit, _) | Command::Toggle(Switch::RateLimit) => false,
            Command::Set(_, on) => on && slot.enabled,
            Command::Toggle(_) | Command::Reconnect | Command::Reset7500 => slot.enabled,
            Command::SetOption(..) | Command::Configure(_) | Command::Flush { .. } => false,
        }
    }

    fn any_enabled(&self) -> bool {
        self.slots.iter().any(|slot| slot.enabled)
    }

    /// Handles a captured packet. One that cannot be parsed is passed through.
    pub fn on_packet(&mut self, raw: RawPacket, now: Instant) -> Vec<Action> {
        self.run(now);
        let mut packet = match Packet::parse(self.provider(), raw, now) {
            Ok(packet) => packet,
            Err(raw) => {
                self.traffic.pass_raw(raw);
                return self.traffic.take();
            }
        };
        self.count(&packet);
        if self.provider() == ProviderId::Tcp30k {
            if let Some(event) = self.uploads.see(&packet, now) {
                self.traffic.event(event);
            }
        }
        self.traffic.store(&mut packet, now);
        self.greet(&packet);
        self.traffic.kept = None;
        let owners = self.blockers(&packet, now);
        let (remote, inbound, length) = (packet.remote, packet.inbound, packet.len());
        let judged = |outcome| Event::Packet {
            remote,
            inbound,
            length,
            outcome,
        };
        if !owners.is_empty() {
            let outcome = self.block(packet, &owners);
            self.traffic.event(judged(outcome));
            return self.traffic.take();
        }
        for slot in self.slots.iter_mut().filter(|slot| slot.enabled) {
            slot.module.edit(&mut packet, now);
        }
        let delay = self
            .slots
            .iter_mut()
            .filter(|slot| slot.enabled)
            .find_map(|slot| slot.module.postpone(&packet));
        let outcome = if self.traffic.must_queue(&packet, delay) {
            PacketOutcome::Delayed
        } else if packet.is_edited() {
            PacketOutcome::Modified
        } else {
            PacketOutcome::Passed
        };
        self.traffic.event(judged(outcome));
        self.traffic.forward(packet, delay, now);
        self.traffic.take()
    }

    /// Finishes with a packet that these modules did not let through.
    fn block(&mut self, packet: Packet, owners: &[ModuleId]) -> PacketOutcome {
        let kept = self.traffic.block(packet, owners);
        if let Some(outcome) = self.traffic.kept {
            return outcome;
        }
        let mut modules = self.slots.iter().map(|slot| &slot.module);
        if !kept {
            PacketOutcome::Dropped
        } else if modules.all(|module| module.delays() || !owners.contains(&module.id())) {
            PacketOutcome::Delayed
        } else {
            PacketOutcome::Held
        }
    }

    fn count(&mut self, packet: &Packet) {
        let bytes = u64::try_from(packet.len()).unwrap_or(0);
        let counters = &mut self.traffic.counters;
        if packet.inbound {
            counters.inbound_packets += 1;
            counters.inbound_bytes += bytes;
        } else {
            counters.outbound_packets += 1;
            counters.outbound_bytes += bytes;
        }
    }

    /// Notices the text that opens a new 30K connection.
    fn greet(&mut self, packet: &Packet) {
        if self.provider() == ProviderId::Tcp30k && is_greeting(packet.payload()) {
            self.traffic.event(Event::NewInstance {
                remote: packet.remote,
            });
        }
    }

    /// The modules that do not let a packet through.
    fn blockers(&mut self, packet: &Packet, now: Instant) -> Vec<ModuleId> {
        let xbox = self.provider() == ProviderId::Xbox3074 && self.any_enabled();
        if xbox {
            if let Some(blocker) = self.first_blocker(packet, true, now) {
                return vec![blocker];
            }
            let traffic = &self.traffic;
            let resync = self
                .slots
                .iter()
                .any(|slot| slot.module.wants_resync(traffic));
            // Resyncs are followed all the time, so that a block turned on in
            // the middle of one lets the rest through. But the logic also holds
            // back data during one, which must not happen with no block on.
            let blocking = self
                .slots
                .iter()
                .any(|slot| slot.enabled && slot.module.active_since().is_some());
            match resync::check(&mut self.traffic, packet, resync, now) {
                Some(allow) if allow || !blocking => return Vec::new(),
                Some(_) => return vec![ModuleId::Pve],
                None => {}
            }
        }
        if self.provider().is_tcp() {
            let traffic = &mut self.traffic;
            return self
                .slots
                .iter_mut()
                .filter(|slot| slot.enabled)
                .filter_map(|slot| {
                    let allow = slot.module.allow(packet, traffic, now);
                    (!allow).then(|| slot.module.id())
                })
                .collect();
        }
        self.first_blocker(packet, false, now).into_iter().collect()
    }

    fn first_blocker(
        &mut self,
        packet: &Packet,
        before_resync: bool,
        now: Instant,
    ) -> Option<ModuleId> {
        let traffic = &mut self.traffic;
        self.slots
            .iter_mut()
            .filter(|slot| slot.enabled && slot.module.before_resync() == before_resync)
            .find_map(|slot| {
                let allow = slot.module.allow(packet, traffic, now);
                (!allow).then(|| slot.module.id())
            })
    }

    /// Does everything that is due.
    pub fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now);
        self.traffic.take()
    }

    fn run(&mut self, now: Instant) {
        for slot in &mut self.slots {
            slot.module.poll(&mut self.traffic, now);
        }
        self.traffic.run(now);
    }

    /// When [`poll`](Self::poll) next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.slots
            .iter()
            .filter_map(|slot| slot.module.deadline(&self.traffic))
            .chain(self.traffic.deadline())
            .min()
    }

    /// Carries out a command.
    pub fn command(&mut self, command: Command, now: Instant) -> Vec<Action> {
        self.run(now);
        if command.provider() != self.provider() {
            self.traffic.event(Event::CommandIgnored(command));
            return self.traffic.take();
        }
        match command {
            Command::Configure(config) => {
                for slot in &mut self.slots {
                    slot.module.configure(&config);
                }
            }
            Command::Flush { inbound, .. } => {
                self.traffic.flush_everything(inbound, now);
                if inbound != Some(false) {
                    self.slots.iter_mut().for_each(|slot| slot.module.flushed());
                }
            }
            _ => self.module_command(command, now),
        }
        if !self.any_enabled() {
            // Nothing new is captured from here on. Like the original, this
            // throws away what is still held.
            self.traffic.drop_all_held();
            self.traffic.clear_history();
        }
        self.run(now);
        self.traffic.take()
    }

    fn module_command(&mut self, command: Command, now: Instant) {
        let traffic = &mut self.traffic;
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| Some(slot.module.id()) == command.module());
        let handled = match (slot, command) {
            (None, _) | (_, Command::Configure(_) | Command::Flush { .. }) => false,
            (Some(slot), Command::Enable(module, on)) => {
                if slot.enabled != on {
                    slot.enabled = on;
                    if on {
                        slot.module.enable(now);
                    } else {
                        slot.module.disable(traffic, now);
                    }
                    traffic.event(Event::ModuleEnabled { module, on });
                }
                true
            }
            (Some(slot), Command::SetOption(option, on)) => {
                slot.module.set_option(option, on);
                true
            }
            (Some(slot), _) if !slot.enabled => false,
            (Some(slot), Command::Set(switch, on)) => {
                slot.module.set(switch, on, Reason::Command, traffic, now);
                true
            }
            (Some(slot), Command::Toggle(switch)) => {
                let on = slot.module.switches().contains(&(switch, true));
                slot.module.set(switch, !on, Reason::Command, traffic, now);
                true
            }
            (Some(slot), Command::Reconnect | Command::Reset7500) => {
                slot.module.trigger(traffic, now);
                if command == Command::Reset7500 {
                    self.slots.iter_mut().for_each(|slot| slot.module.flushed());
                }
                true
            }
        };
        if !handled {
            traffic.event(Event::CommandIgnored(command));
        }
    }

    /// Disables every module and turns its switches off, for shutting down or
    /// when capturing has failed. Held TCP segments and packets on their way
    /// out are sent. Held 3074 and 27K packets are dropped, as when their
    /// module is disabled.
    pub fn shutdown(&mut self, now: Instant) -> Vec<Action> {
        let enabled: Vec<ModuleId> = self
            .slots
            .iter()
            .filter(|slot| slot.enabled)
            .map(|slot| slot.module.id())
            .collect();
        let mut actions = Vec::new();
        for module in enabled {
            actions.extend(self.command(Command::Enable(module, false), now));
        }
        // Some modules keep their switches when disabled. Enabling them again
        // later must not bring back a block that nobody asked for any more.
        for slot in &mut self.slots {
            for (switch, on) in slot.module.switches() {
                if on {
                    let reason = Reason::ModuleDisabled;
                    slot.module
                        .set(switch, false, reason, &mut self.traffic, now);
                }
            }
        }
        self.traffic.finish_flushes(now);
        actions.extend(self.traffic.take());
        actions
    }

    /// The current state.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            provider: self.provider(),
            modules: self
                .slots
                .iter()
                .map(|slot| ModuleSnapshot {
                    module: slot.module.id(),
                    enabled: slot.enabled,
                    active_since: slot.module.active_since().filter(|_| slot.enabled),
                    ends_at: slot.module.ends_at().filter(|_| slot.enabled),
                    held: match slot.module.id() {
                        ModuleId::SizeFilter3074
                        | ModuleId::SizeFilter27k
                        | ModuleId::SizeFilter30k
                        | ModuleId::SizeFilter7500 => self.traffic.queued(),
                        id => self.traffic.held_by(id),
                    },
                    switches: slot.module.switches(),
                })
                .collect(),
            connections: self.traffic.live_connections(),
            held: self.traffic.held_packets(),
            counters: self.traffic.counters,
        }
    }
}

/// Whether the first word begins with "DESTINY". A word is seven or more
/// letters, digits or bars and does not start with a digit: the original
/// searches for `(?!\d)[A-Z|a-z|\d]{7,}`.
fn is_greeting(payload: &[u8]) -> bool {
    let in_word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'|';
    payload
        .windows(7)
        .find(|window| !window[0].is_ascii_digit() && window.iter().all(in_word))
        .is_some_and(|window| window == b"DESTINY")
}
