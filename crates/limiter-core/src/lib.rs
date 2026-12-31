//! Packet engine decision logic, ported from the C# tool Stopwatch.
//!
//! Pure logic: no OS calls, threads or clock. Each [`ProviderEngine`] handles
//! one group of traffic. The caller feeds it captured packets, commands and the
//! time, and carries out the [`Action`]s it returns, in order.

mod command;
mod engine;
mod modules;
mod packet;
mod provider;
mod resync;
mod tcp;
mod traffic;
mod upload;

pub use command::{
    Action, Command, Config, Counters, Event, ModuleId, ModuleOption, ModuleSnapshot, NearSize,
    PacketOutcome, Reason, ReconnectProblem, Snapshot, Switch,
};
pub use engine::ProviderEngine;
pub use packet::{DivertAddress, OutPacket, Packet, RawPacket, ACK, FIN, PSH, RST, SYN};
pub use provider::ProviderId;
