//! The four groups of game traffic.

use std::ops::RangeInclusive;
use std::time::Duration;

/// A group of game traffic, captured and handled on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProviderId {
    /// UDP 3074.
    Xbox3074,
    /// UDP 27015-27200.
    Players27k,
    /// TCP 30000-30009.
    Tcp30k,
    /// TCP 7500-7509.
    Tcp7500,
}

impl ProviderId {
    /// Every provider.
    pub const ALL: [ProviderId; 4] = [
        ProviderId::Xbox3074,
        ProviderId::Players27k,
        ProviderId::Tcp30k,
        ProviderId::Tcp7500,
    ];

    /// Remote ports in this group.
    pub fn ports(self) -> RangeInclusive<u16> {
        match self {
            ProviderId::Xbox3074 => 3074..=3074,
            ProviderId::Players27k => 27015..=27200,
            ProviderId::Tcp30k => 30000..=30009,
            ProviderId::Tcp7500 => 7500..=7509,
        }
    }

    /// Whether the group is TCP rather than UDP.
    pub fn is_tcp(self) -> bool {
        matches!(self, ProviderId::Tcp30k | ProviderId::Tcp7500)
    }

    /// How long packets stay in a connection's history.
    pub fn history(self) -> Duration {
        match self {
            ProviderId::Tcp30k => Duration::from_secs(20),
            _ => Duration::from_secs(5),
        }
    }

    /// The WinDivert filter for this group.
    pub fn filter(self) -> &'static str {
        match self {
            ProviderId::Xbox3074 => "udp and remotePort == 3074",
            ProviderId::Players27k => "udp and remotePort >= 27015 and remotePort <= 27200",
            ProviderId::Tcp30k => "tcp and remotePort >= 30000 and remotePort <= 30009",
            ProviderId::Tcp7500 => "tcp and remotePort >= 7500 and remotePort <= 7509",
        }
    }
}
