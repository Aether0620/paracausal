//! The modules, one file each.

mod alt;
mod api;
mod auto_join;
mod instance;
mod motes;
mod perma;
mod pve;
mod pvp;
mod reconnect;
mod revive;
mod ron;
mod size_filter;
mod slow_30k;
mod solo;
mod stall;
mod super_30k;

use std::time::{Duration, Instant};

use crate::command::{Config, Event, ModuleId, ModuleOption, Reason, Switch};
use crate::packet::Packet;
use crate::provider::ProviderId;
use crate::traffic::Traffic;

/// Longest time a setting can ask for, so that adding it to the clock is safe.
const MAX_TIME: Duration = Duration::from_secs(24 * 60 * 60);

/// The payload size of the 30K keepalive that every BobLimt 30K block lets
/// through.
///
/// Held data stays in order when it does: the packet keeps its own sequence
/// number, so the game's TCP stack puts it in its place once the data before it
/// is released.
const KEEPALIVE: usize = 73;

/// Whether this is one of the 30K keepalives that the slows let through.
fn is_keepalive(packet: &Packet) -> bool {
    matches!(packet.len(), 52 | 53 | KEEPALIVE)
}

fn capped(time: Duration) -> Duration {
    time.min(MAX_TIME)
}

/// Decides about packets of one provider. Modules know nothing of each other.
///
/// Who owns what is held:
///
/// - UDP packets have one owner, the module that asked `traffic` to hold them.
/// - TCP segments have one claim per module that did not let them through. They
///   leave when the last claim is given up, so a module that is turned off or
///   flushes can neither release nor lose what another one still holds. The
///   module that gives up the last claim decides whether they are sent.
pub(crate) trait Module: std::fmt::Debug + Send {
    fn id(&self) -> ModuleId;

    /// Since when it has been acting on packets, if it is.
    fn active_since(&self) -> Option<Instant>;

    /// Its switches and their states.
    fn switches(&self) -> Vec<(Switch, bool)>;

    /// The module was started.
    fn enable(&mut self, _now: Instant) {}

    /// The module is being stopped. It must let go of every packet it holds.
    fn disable(&mut self, traffic: &mut Traffic, now: Instant);

    /// Sets one of its switches.
    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    );

    fn set_option(&mut self, _option: ModuleOption, _on: bool) {}

    /// Takes a setting. Every module of the provider is offered it.
    fn configure(&mut self, _config: &Config) {}

    /// Everything held was sent or dropped from outside.
    fn flushed(&mut self) {}

    /// Runs a one-time action.
    fn trigger(&mut self, _traffic: &mut Traffic, _now: Instant) {}

    /// Whether to let a packet through. A module that wants to keep a UDP
    /// packet for later has to ask `traffic` to hold it. A TCP segment it does
    /// not let through is always held until it calls `release_claims`.
    ///
    /// The first UDP module to say no ends the evaluation. TCP packets are shown
    /// to every module.
    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool;

    /// Does what is due.
    fn poll(&mut self, _traffic: &mut Traffic, _now: Instant) {}

    /// When `poll` has something to do.
    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        None
    }

    /// When it will turn itself off, if that is known.
    fn ends_at(&self) -> Option<Instant> {
        None
    }

    /// Whether what it does not let through only has to wait for some time.
    fn delays(&self) -> bool {
        false
    }

    /// Changes an allowed packet.
    fn edit(&mut self, _packet: &mut Packet, _now: Instant) {}

    /// Extra time an allowed packet has to wait.
    fn postpone(&mut self, _packet: &Packet) -> Option<Duration> {
        None
    }

    /// Whether 3074 resyncs should be let through.
    fn wants_resync(&self, _traffic: &Traffic) -> bool {
        false
    }

    /// Whether it is asked before the 3074 resync logic.
    fn before_resync(&self) -> bool {
        false
    }
}

/// A provider's modules in evaluation order. `seed` is for the size filter.
pub(crate) fn for_provider(provider: ProviderId, seed: u64) -> Vec<Box<dyn Module>> {
    use crate::command::ModuleId as Id;
    use stall::{Plan, Stall};

    let filter = |id, switch| Box::new(size_filter::SizeFilter::new(id, switch, provider, seed));
    let seconds = Duration::from_secs;
    match provider {
        ProviderId::Xbox3074 => vec![
            Box::new(perma::Perma::default()),
            Box::new(motes::Motes::default()),
            Box::new(pve::Pve::new()),
            Box::new(alt::Alt::new(
                Id::PveAlt,
                Switch::PveAltInbound,
                Switch::PveAltOutbound,
            )),
            filter(Id::SizeFilter3074, Switch::SizeFilter3074),
        ],
        ProviderId::Players27k => vec![
            Box::new(revive::Revive::default()),
            Box::new(solo::Solo::default()),
            Box::new(pvp::Pvp::new()),
            Box::new(alt::Alt::new(
                Id::PvpAlt,
                Switch::PvpAltInbound,
                Switch::PvpAltOutbound,
            )),
            filter(Id::SizeFilter27k, Switch::SizeFilter27k),
        ],
        ProviderId::Tcp30k => vec![
            Box::new(reconnect::Reconnect::new(Id::Reconnect)),
            Box::new(instance::Instance30k::new()),
            Box::new(slow_30k::Slow30k::slow()),
            Box::new(Stall::new(
                Id::Timed30k,
                Switch::Timed30k,
                Plan::Timed { hold: seconds(13) },
            )),
            Box::new(super_30k::Stalls::infinite()),
            Box::new(Stall::new(
                Id::Deploy30k,
                Switch::Deploy30k,
                Plan::Deploy {
                    first: seconds(11),
                    release: seconds(3),
                    second: seconds(7),
                },
            )),
            Box::new(super_30k::Stalls::super_30k()),
            Box::new(ron::Ron30k::new()),
            Box::new(auto_join::AutoJoin::default()),
            Box::new(slow_30k::Slow30k::load()),
            filter(Id::SizeFilter30k, Switch::SizeFilter30k),
        ],
        ProviderId::Tcp7500 => vec![
            Box::new(reconnect::Reconnect::new(Id::Reset7500)),
            Box::new(api::Api::new()),
            filter(Id::SizeFilter7500, Switch::SizeFilter7500),
        ],
    }
}

fn changed(traffic: &mut Traffic, switch: Switch, on: bool, reason: Reason) {
    traffic.event(Event::SwitchChanged { switch, on, reason });
}
