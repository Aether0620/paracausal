//! What goes into and comes out of an engine.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::packet::OutPacket;
use crate::provider::ProviderId;

/// A module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ModuleId {
    /// 3074 block and slow.
    Pve,
    /// Revive 27K.
    Revive,
    /// Solo 27K.
    Solo,
    /// 27K block.
    Pvp,
    /// 30K block.
    Instance,
    /// 30K reconnect.
    Reconnect,
    /// 7500 block.
    Api,
    /// 3074 Perma: blocks both directions and keeps nothing.
    Perma,
    /// 3074 Motes: its own download block.
    Motes,
    /// 3074 Alt: a second block that never buffers.
    PveAlt,
    /// 27K Alt: a second block that never buffers.
    PvpAlt,
    /// 7500 reset, also known as Weasel.
    Reset7500,
    /// 30K Slow.
    Slow30k,
    /// 30K timed block.
    Timed30k,
    /// Infinite 30K.
    Infinite30k,
    /// 4th Deploy.
    Deploy30k,
    /// Super 30K.
    Super30k,
    /// RON 30K.
    Ron30k,
    /// Auto Join.
    AutoJoin,
    /// The 30K hold of Load Manipulation.
    LoadHold,
    /// Size filter on 3074.
    SizeFilter3074,
    /// Size filter on 27K.
    SizeFilter27k,
    /// Size filter on 30K.
    SizeFilter30k,
    /// Size filter on 7500.
    SizeFilter7500,
}

impl ModuleId {
    /// Every module.
    pub const ALL: [ModuleId; 24] = [
        ModuleId::Pve,
        ModuleId::Revive,
        ModuleId::Solo,
        ModuleId::Pvp,
        ModuleId::Instance,
        ModuleId::Reconnect,
        ModuleId::Api,
        ModuleId::Perma,
        ModuleId::Motes,
        ModuleId::PveAlt,
        ModuleId::PvpAlt,
        ModuleId::Reset7500,
        ModuleId::Slow30k,
        ModuleId::Timed30k,
        ModuleId::Infinite30k,
        ModuleId::Deploy30k,
        ModuleId::Super30k,
        ModuleId::Ron30k,
        ModuleId::AutoJoin,
        ModuleId::LoadHold,
        ModuleId::SizeFilter3074,
        ModuleId::SizeFilter27k,
        ModuleId::SizeFilter30k,
        ModuleId::SizeFilter7500,
    ];

    /// The provider that runs this module.
    pub fn provider(self) -> ProviderId {
        match self {
            ModuleId::Pve
            | ModuleId::Perma
            | ModuleId::Motes
            | ModuleId::PveAlt
            | ModuleId::SizeFilter3074 => ProviderId::Xbox3074,
            ModuleId::Revive
            | ModuleId::Solo
            | ModuleId::Pvp
            | ModuleId::PvpAlt
            | ModuleId::SizeFilter27k => ProviderId::Players27k,
            ModuleId::Instance
            | ModuleId::Reconnect
            | ModuleId::Slow30k
            | ModuleId::Timed30k
            | ModuleId::Infinite30k
            | ModuleId::Deploy30k
            | ModuleId::Super30k
            | ModuleId::Ron30k
            | ModuleId::AutoJoin
            | ModuleId::LoadHold
            | ModuleId::SizeFilter30k => ProviderId::Tcp30k,
            ModuleId::Api | ModuleId::Reset7500 | ModuleId::SizeFilter7500 => ProviderId::Tcp7500,
        }
    }
}

/// An on/off switch inside a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Switch {
    /// 3074 DL.
    PveInbound,
    /// 3074 UL.
    PveOutbound,
    /// 3074 DL Slow.
    PveSlowInbound,
    /// 3074 UL Slow.
    PveSlowOutbound,
    /// 27K DL.
    PvpInbound,
    /// 27K UL.
    PvpOutbound,
    /// Revive 27K. Turns itself off.
    Revive,
    /// Solo 27K.
    Solo,
    /// 30K.
    Instance,
    /// 7500. Can turn itself off.
    Api,
    /// 3074 Perma.
    Perma,
    /// 3074 Motes.
    Motes,
    /// 3074 Alt DL.
    PveAltInbound,
    /// 3074 Alt UL.
    PveAltOutbound,
    /// 27K Alt DL.
    PvpAltInbound,
    /// 27K Alt UL.
    PvpAltOutbound,
    /// Lets data through 30K at a limited speed instead of holding it all. Does
    /// nothing while 30K itself is off.
    RateLimit,
    /// 30K Slow.
    Slow30k,
    /// 30K timed block. Turns itself off.
    Timed30k,
    /// Infinite 30K.
    Infinite30k,
    /// 4th Deploy. Turns itself off.
    Deploy30k,
    /// Super 30K.
    Super30k,
    /// RON 30K.
    Ron30k,
    /// Auto Join. Turns itself off.
    AutoJoin,
    /// The 30K hold of Load Manipulation.
    LoadHold,
    /// Size filter on 3074.
    SizeFilter3074,
    /// Size filter on 27K.
    SizeFilter27k,
    /// Size filter on 30K.
    SizeFilter30k,
    /// Size filter on 7500.
    SizeFilter7500,
}

impl Switch {
    /// The module this switch belongs to.
    pub fn module(self) -> ModuleId {
        match self {
            Switch::PveInbound
            | Switch::PveOutbound
            | Switch::PveSlowInbound
            | Switch::PveSlowOutbound => ModuleId::Pve,
            Switch::PvpInbound | Switch::PvpOutbound => ModuleId::Pvp,
            Switch::Revive => ModuleId::Revive,
            Switch::Solo => ModuleId::Solo,
            Switch::Instance | Switch::RateLimit => ModuleId::Instance,
            Switch::Api => ModuleId::Api,
            Switch::Perma => ModuleId::Perma,
            Switch::Motes => ModuleId::Motes,
            Switch::PveAltInbound | Switch::PveAltOutbound => ModuleId::PveAlt,
            Switch::PvpAltInbound | Switch::PvpAltOutbound => ModuleId::PvpAlt,
            Switch::Slow30k => ModuleId::Slow30k,
            Switch::Timed30k => ModuleId::Timed30k,
            Switch::Infinite30k => ModuleId::Infinite30k,
            Switch::Deploy30k => ModuleId::Deploy30k,
            Switch::Super30k => ModuleId::Super30k,
            Switch::Ron30k => ModuleId::Ron30k,
            Switch::AutoJoin => ModuleId::AutoJoin,
            Switch::LoadHold => ModuleId::LoadHold,
            Switch::SizeFilter3074 => ModuleId::SizeFilter3074,
            Switch::SizeFilter27k => ModuleId::SizeFilter27k,
            Switch::SizeFilter30k => ModuleId::SizeFilter30k,
            Switch::SizeFilter7500 => ModuleId::SizeFilter7500,
        }
    }
}

/// An on/off module setting. All but `LoadKeepalives` are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ModuleOption {
    /// Keep blocked 3074 packets for release.
    PveBuffer,
    /// Let 3074 resyncs through.
    PveAutoResync,
    /// Keep blocked 27K packets for release.
    PvpBuffer,
    /// Let 27K resyncs through.
    PvpAutoResync,
    /// Replay held 30K packets.
    InstanceBuffer,
    /// Replay held 7500 packets.
    ApiBuffer,
    /// Turn 7500 off when the server resets the connection.
    ApiSelfDisable,
    /// Let small keepalive packets through the Load Manipulation hold.
    LoadKeepalives,
}

impl ModuleOption {
    /// The module this option belongs to.
    pub fn module(self) -> ModuleId {
        match self {
            ModuleOption::PveBuffer | ModuleOption::PveAutoResync => ModuleId::Pve,
            ModuleOption::PvpBuffer | ModuleOption::PvpAutoResync => ModuleId::Pvp,
            ModuleOption::InstanceBuffer => ModuleId::Instance,
            ModuleOption::ApiBuffer | ModuleOption::ApiSelfDisable => ModuleId::Api,
            ModuleOption::LoadKeepalives => ModuleId::LoadHold,
        }
    }
}

/// A packet size with a tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NearSize {
    /// Payload bytes.
    pub size: u32,
    /// Bytes above or below that still match. 0 is exact.
    pub tolerance: u32,
}

impl NearSize {
    pub(crate) fn matches(self, length: usize) -> bool {
        u32::try_from(length).is_ok_and(|length| length.abs_diff(self.size) <= self.tolerance)
    }
}

/// Module settings with values. They work whether or not the module is enabled.
/// Times are capped at one day. A time that is already running keeps its old
/// value, except for automatic unticks, which use the new one at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Config {
    /// Gap between packets for 3074 Slow. 1 s, as in the original.
    Slow3074 {
        /// DL Slow.
        inbound: Duration,
        /// UL Slow.
        outbound: Duration,
    },
    /// Turns 3074 Motes off after this long. Default `None`.
    Motes {
        /// `None` = until it is unticked.
        auto_untick: Option<Duration>,
    },
    /// Turns 7500 off after this long. Default `None`.
    Api {
        /// `None` = until it is unticked.
        auto_untick: Option<Duration>,
    },
    /// Turns 30K off after this long. Default `None`.
    Instance {
        /// `None` = until it is unticked.
        auto_untick: Option<Duration>,
    },
    /// Speed of the 30K rate limit. Default 125,000.
    RateLimit {
        /// Payload bytes per second.
        bytes_per_second: u32,
    },
    /// How late 30K Slow makes each incoming packet. Default 6 s.
    Slow30k {
        /// The delay.
        delay: Duration,
    },
    /// How late Load Manipulation makes each incoming 30K packet. Default 6 s.
    LoadHold {
        /// The delay.
        delay: Duration,
    },
    /// 30K timed block. Default 13 s.
    Timed30k {
        /// Length of the block.
        hold: Duration,
    },
    /// 4th Deploy. Default 11 s, 3 s and 7 s.
    Deploy30k {
        /// Length of the first block.
        first: Duration,
        /// Pause between the blocks.
        release: Duration,
        /// Length of the second block.
        second: Duration,
    },
    /// Super 30K. Default 15 s and no automatic untick. The pause between two
    /// stalls is not a time: it lasts for three outgoing packets.
    Super30k {
        /// Length of the first stall, at least 1 s. Each repeat is 1 s
        /// shorter than this.
        stall: Duration,
        /// `None` = until it is unticked.
        auto_untick: Option<Duration>,
    },
    /// The packet that makes RON 30K send what it holds, once. Default
    /// 718 +/- 20.
    Ron30k {
        /// `None` = only when it is unticked.
        trigger: Option<NearSize>,
    },
    /// Auto Join. By default it holds at once and never unticks by itself.
    AutoJoin {
        /// Start holding after this packet. `None` = right away.
        start: Option<NearSize>,
        /// Untick at this packet. `None` = never.
        end: Option<NearSize>,
        /// Time between the end packet and the untick.
        untick_delay: Duration,
    },
    /// Which packets a size filter delays, and by how much. Default nothing.
    SizeFilter {
        /// The provider whose filter this is for.
        provider: ProviderId,
        /// Smallest payload that matches.
        min: u32,
        /// Largest payload that matches. 0 = the filter is not set up.
        max: u32,
        /// Delay the packets outside the range instead.
        invert: bool,
        /// Shortest delay.
        delay_min: Duration,
        /// Longest delay.
        delay_max: Duration,
    },
}

impl Config {
    /// The provider this setting is for.
    pub fn provider(self) -> ProviderId {
        match self {
            Config::Slow3074 { .. } | Config::Motes { .. } => ProviderId::Xbox3074,
            Config::Api { .. } => ProviderId::Tcp7500,
            Config::SizeFilter { provider, .. } => provider,
            Config::Instance { .. }
            | Config::RateLimit { .. }
            | Config::Slow30k { .. }
            | Config::LoadHold { .. }
            | Config::Timed30k { .. }
            | Config::Deploy30k { .. }
            | Config::Super30k { .. }
            | Config::Ron30k { .. }
            | Config::AutoJoin { .. } => ProviderId::Tcp30k,
        }
    }
}

/// An instruction for an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Start or stop a module. Traffic is only captured while a module is
    /// enabled, and switches only work on enabled modules.
    Enable(ModuleId, bool),
    /// Set a switch.
    Set(Switch, bool),
    /// Flip a switch.
    Toggle(Switch),
    /// Change a setting.
    SetOption(ModuleOption, bool),
    /// Change a setting that has a value.
    Configure(Config),
    /// Send everything held on a provider at once, without unticking anything.
    /// With 3074 this is "Reinject". Does nothing while 3074 Perma is on.
    Flush {
        /// The provider.
        provider: ProviderId,
        /// Only this direction, or both.
        inbound: Option<bool>,
    },
    /// Reset the 30K connections once.
    Reconnect,
    /// Reset the 7500 connections once ("7500 Reset", "Weasel").
    Reset7500,
}

impl Command {
    /// The module this command is for, if it is for a single one.
    pub fn module(self) -> Option<ModuleId> {
        match self {
            Command::Enable(module, _) => Some(module),
            Command::Set(switch, _) | Command::Toggle(switch) => Some(switch.module()),
            Command::SetOption(option, _) => Some(option.module()),
            Command::Configure(_) | Command::Flush { .. } => None,
            Command::Reconnect => Some(ModuleId::Reconnect),
            Command::Reset7500 => Some(ModuleId::Reset7500),
        }
    }

    /// The provider whose engine carries it out.
    pub fn provider(self) -> ProviderId {
        match self {
            Command::Enable(module, _) => module.provider(),
            Command::Set(switch, _) | Command::Toggle(switch) => switch.module().provider(),
            Command::SetOption(option, _) => option.module().provider(),
            Command::Configure(config) => config.provider(),
            Command::Flush { provider, .. } => provider,
            Command::Reconnect => ProviderId::Tcp30k,
            Command::Reset7500 => ProviderId::Tcp7500,
        }
    }
}

/// Why a switch changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// A command.
    Command,
    /// Its opposite was turned on: block and slow exclude each other.
    Replaced,
    /// Its module was disabled.
    ModuleDisabled,
    /// Its own time limit.
    TimedOut,
    /// It finished its job.
    Finished,
    /// The server reset the connection.
    ConnectionReset,
}

/// Why a connection could not be reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReconnectProblem {
    /// Only IPv4 is supported.
    Ipv6,
    /// No recent data in both directions to copy from.
    NoRecentData,
}

/// What was done with a captured packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacketOutcome {
    /// Sent on at once, unchanged.
    Passed,
    /// Sent on at once with another TCP window. Only Super 30K does this.
    Modified,
    /// Kept by a block. It can still be thrown away later, for example if
    /// buffering is off when the block ends.
    Held,
    /// Kept for a limited time by a slow, Load Manipulation or a size filter.
    /// Super 30K may have changed it as well.
    Delayed,
    /// Thrown away. A resync can still send a 3074 packet later.
    Dropped,
}

/// Something worth telling the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A module was started or stopped.
    ModuleEnabled {
        /// The module.
        module: ModuleId,
        /// Its new state.
        on: bool,
    },
    /// A switch changed.
    SwitchChanged {
        /// The switch.
        switch: Switch,
        /// Its new state.
        on: bool,
        /// Why.
        reason: Reason,
    },
    /// A packet was captured and judged.
    Packet {
        /// The far end.
        remote: SocketAddr,
        /// Direction.
        inbound: bool,
        /// Payload length.
        length: usize,
        /// What was done with it.
        outcome: PacketOutcome,
    },
    /// The game sent something on a 30K connection, or the server acknowledged
    /// something. Also comes about once a second while there is other traffic.
    /// Data that is sent again does not count twice.
    Upload {
        /// The server.
        remote: SocketAddr,
        /// The port on this PC. Together with `remote` it names the connection.
        local_port: u16,
        /// Payload bytes sent since the connection was first seen. Starts again
        /// from 0 if the connection does.
        sent: u64,
        /// How many of those the server has acknowledged.
        acknowledged: u64,
        /// False in the last report of a connection that was closed or reset.
        open: bool,
    },
    /// A packet that was reported as anything but passed or modified goes out
    /// after all.
    PacketReleased {
        /// The far end.
        remote: SocketAddr,
        /// Direction.
        inbound: bool,
        /// Payload length.
        length: usize,
    },
    /// 3074 traffic started after more than 10 s of silence.
    InstanceStarted,
    /// The 30K server greeted a new connection.
    NewInstance {
        /// The server.
        remote: SocketAddr,
    },
    /// A 3074 resync began.
    ResyncStarted {
        /// The far end.
        remote: SocketAddr,
    },
    /// One direction of a 3074 resync finished.
    ResyncFinished {
        /// The far end.
        remote: SocketAddr,
        /// The direction.
        inbound: bool,
    },
    /// 27K began letting a reconnection through.
    BreatheStarted {
        /// The far end.
        remote: SocketAddr,
    },
    /// 27K stopped letting it through.
    BreatheFinished {
        /// The far end.
        remote: SocketAddr,
    },
    /// Revive found the connection to block.
    ReviveFound {
        /// The far end.
        remote: SocketAddr,
    },
    /// 7500 has caught a full message and lets the rest through.
    Captured {
        /// The server.
        remote: SocketAddr,
    },
    /// RON 30K saw its trigger packet and sent everything. Once per tick.
    Triggered {
        /// The server.
        remote: SocketAddr,
    },
    /// Auto Join saw its start packet and holds from here on.
    AutoJoinStarted {
        /// The server.
        remote: SocketAddr,
    },
    /// Auto Join saw its end packet.
    AutoJoinEnding {
        /// The server.
        remote: SocketAddr,
    },
    /// The first full segment that 7500 holds came again: the server is stuck
    /// on it. This has no effect.
    CapacityReached {
        /// The server.
        remote: SocketAddr,
    },
    /// Held TCP packets were released.
    Replayed {
        /// The server.
        remote: SocketAddr,
        /// Packets sent.
        sent: usize,
        /// Packets thrown away.
        dropped: usize,
    },
    /// Held UDP packets were thrown away.
    HeldDropped {
        /// How many.
        packets: usize,
    },
    /// A connection was reset.
    Reconnected {
        /// The server.
        remote: SocketAddr,
    },
    /// A connection could not be reset.
    ReconnectSkipped {
        /// The server.
        remote: SocketAddr,
        /// Why.
        problem: ReconnectProblem,
    },
    /// A command was for another provider or a disabled module.
    CommandIgnored(Command),
}

/// Something the caller must do, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Put a packet on the network.
    Send(OutPacket),
    /// Pass an event on.
    Event(Event),
}

/// Running totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Payload bytes captured inbound.
    pub inbound_bytes: u64,
    /// Payload bytes captured outbound.
    pub outbound_bytes: u64,
    /// Packets captured inbound.
    pub inbound_packets: u64,
    /// Packets captured outbound.
    pub outbound_packets: u64,
    /// Packets not let through straight away.
    pub blocked_packets: u64,
    /// Packets that could not be parsed and were passed through.
    pub unparsed_packets: u64,
}

/// One module's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSnapshot {
    /// The module.
    pub module: ModuleId,
    /// Whether it was started.
    pub enabled: bool,
    /// Since when it has been doing something, if it is.
    pub active_since: Option<Instant>,
    /// When it will turn itself off, if that is known.
    pub ends_at: Option<Instant>,
    /// Packets it holds. 30K modules can hold the same packet together.
    pub held: usize,
    /// Its switches.
    pub switches: Vec<(Switch, bool)>,
}

/// An engine's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The provider.
    pub provider: ProviderId,
    /// Its modules in evaluation order.
    pub modules: Vec<ModuleSnapshot>,
    /// Connections with recent traffic.
    pub connections: usize,
    /// Packets waiting to be sent or dropped.
    pub held: usize,
    /// Totals since the engine was created.
    pub counters: Counters,
    /// When 3074 traffic last started after a silence.
    pub instance_started: Option<Instant>,
    /// The last 3074 packet.
    pub last_packet: Option<Instant>,
}

impl Snapshot {
    /// Time in the current instance, judged by 3074 traffic. It freezes after
    /// 1 s without packets and is zero after 10 s.
    pub fn instance_duration(&self, now: Instant) -> Duration {
        let (Some(started), Some(last)) = (self.instance_started, self.last_packet) else {
            return Duration::ZERO;
        };
        let idle = now.saturating_duration_since(last);
        if idle > Duration::from_secs(10) {
            Duration::ZERO
        } else if idle > Duration::from_secs(1) {
            last.saturating_duration_since(started)
        } else {
            now.saturating_duration_since(started)
        }
    }
}
