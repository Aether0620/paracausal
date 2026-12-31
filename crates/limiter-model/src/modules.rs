//! Every network module and macro the app can switch on.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A monitored connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Port {
    P3074,
    P27k,
    P30k,
    P7500,
}

impl Port {
    pub const ALL: [Self; 4] = [Self::P3074, Self::P27k, Self::P30k, Self::P7500];

    pub fn label(self) -> &'static str {
        match self {
            Self::P3074 => "3074",
            Self::P27k => "27K",
            Self::P30k => "30K",
            Self::P7500 => "7500",
        }
    }
}

/// Which way traffic flows, used for the arrows on badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Download,
    Upload,
    Both,
    /// Not tied to a direction, such as a game macro.
    None,
}

/// How a module behaves when triggered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    /// Stays on until turned off (or until it stops itself).
    Toggle,
    /// Runs once. Use [`crate::UiCommand::TriggerModule`].
    OneShot,
}

/// Section a module is listed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleGroup {
    P3074,
    P27k,
    P7500,
    P30k,
    SwapTriggers,
    Game,
}

impl ModuleGroup {
    pub const ALL: [Self; 6] = [
        Self::P3074,
        Self::P27k,
        Self::P7500,
        Self::P30k,
        Self::SwapTriggers,
        Self::Game,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::P3074 => "3074",
            Self::P27k => "27K",
            Self::P7500 => "7500",
            Self::P30k => "30K",
            Self::SwapTriggers => "SWAP TRIGGERS",
            Self::Game => "GAME",
        }
    }

    /// The port its modules work on, if it is just one.
    pub fn port(self) -> Option<Port> {
        match self {
            Self::P3074 => Some(Port::P3074),
            Self::P27k => Some(Port::P27k),
            Self::P7500 => Some(Port::P7500),
            Self::P30k => Some(Port::P30k),
            Self::SwapTriggers | Self::Game => None,
        }
    }

    /// Modules in this group, in display order.
    pub fn modules(self) -> impl Iterator<Item = ModuleId> {
        ModuleId::ALL
            .iter()
            .copied()
            .filter(move |m| m.info().group == self)
    }
}

/// Fixed facts about a module.
#[derive(Debug, Clone, Copy)]
pub struct ModuleInfo {
    /// Stable name used in saved files and hotkey ids.
    pub id: &'static str,
    /// Full name for lists.
    pub label: &'static str,
    /// Short name for overlay badges.
    pub badge: &'static str,
    pub group: ModuleGroup,
    pub direction: Direction,
    pub kind: ModuleKind,
    /// One or two sentences for the help page.
    pub help: &'static str,
}

macro_rules! modules {
    ($($name:ident: $id:literal, $label:literal, $badge:literal, $group:ident, $dir:ident, $kind:ident, $help:literal;)*) => {
        /// A network module or macro.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ModuleId { $($name,)* }

        impl ModuleId {
            /// All modules in display order.
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            pub const fn info(self) -> ModuleInfo {
                match self {
                    $(Self::$name => ModuleInfo {
                        id: $id,
                        label: $label,
                        badge: $badge,
                        group: ModuleGroup::$group,
                        direction: Direction::$dir,
                        kind: ModuleKind::$kind,
                        help: $help,
                    },)*
                }
            }
        }
    };
}

modules! {
    Dl3074: "3074_dl", "3074 DL", "3074", P3074, Download, Toggle,
        "Blocks incoming 3074 traffic. With Buffering on, held packets are replayed when you untick it.";
    Ul3074: "3074_ul", "3074 UL", "3074", P3074, Upload, Toggle,
        "Blocks outgoing 3074 traffic. With Buffering on, held packets are replayed when you untick it.";
    SlowUl3074: "3074_ul_slow", "3074 UL Slow", "3074 Slow", P3074, Upload, Toggle,
        "Spaces out your outgoing world updates.";
    SlowDl3074: "3074_dl_slow", "3074 DL Slow", "3074 Slow", P3074, Download, Toggle,
        "Spaces out incoming world updates. A long queue can take time to clear.";
    AltDl3074: "3074_alt_dl", "3074 Alt DL", "3074 Alt", P3074, Download, Toggle,
        "Blocks incoming 3074 traffic without ever buffering, so it can run alongside other macros.";
    AltUl3074: "3074_alt_ul", "3074 Alt UL", "3074 Alt", P3074, Upload, Toggle,
        "Blocks outgoing 3074 traffic without ever buffering, so it can run alongside other macros.";
    Reinject3074: "3074_reinject", "Reinject", "Reinject", P3074, None, OneShot,
        "Sends all held 3074 packets now. Everything that is on stays on.";
    Perma3074: "3074_perma", "3074 Perma", "3074 Perma", P3074, Both, Toggle,
        "Blocks both directions of 3074 until you turn it off. Held traffic is not replayed.";
    Motes3074: "3074_motes", "3074 Motes", "Motes", P3074, Download, Toggle,
        "Its own incoming block, until you turn it off. 3074 Buffering and Auto resync count as off meanwhile.";
    Dl27k: "27k_dl", "27k DL", "27K", P27k, Download, Toggle,
        "Blocks incoming 27K traffic. With Buffering on, held packets are replayed when you untick it.";
    Ul27k: "27k_ul", "27k UL", "27K", P27k, Upload, Toggle,
        "Blocks outgoing 27K traffic. With Buffering on, held packets are replayed when you untick it.";
    AltDl27k: "27k_alt_dl", "27k Alt DL", "27K Alt", P27k, Download, Toggle,
        "Another block for incoming 27K traffic, separate from 27k DL.";
    AltUl27k: "27k_alt_ul", "27k Alt UL", "27K Alt", P27k, Upload, Toggle,
        "Another block for outgoing 27K traffic, separate from 27k UL.";
    Revive27k: "27k_revive", "Revive 27k", "Revive", P27k, Both, Toggle,
        "Blocks revive-sized 27K packets and turns itself off shortly after the last one.";
    Solo27k: "27k_solo", "Solo 27k", "Solo", P27k, Both, Toggle,
        "Blocks all 27K traffic while it is on.";
    Block7500: "7500", "7500", "7500", P7500, Download, Toggle,
        "Holds inventory, loot and equip traffic, and sends it when you untick it.";
    Weasel: "7500_weasel", "7500 Reset", "7500 Reset", P7500, Both, OneShot,
        "Drops the 7500 connection once, so the game opens a new one. You may see a Weasel error.";
    ReleaseShot7500: "7500_release_shot", "7500 Release Shot", "Rel. Shot", P7500, None, OneShot,
        "Fires a shot just as 7500 releases. Needs 7500 on: blocks 3074 UL, holds left mouse, turns 7500 off, then releases the first two.";
    Block30k: "30k", "30k", "30K", P30k, Download, Toggle,
        "Holds incoming instance updates.";
    RateLimit30k: "30k_rate_limit", "30k Rate Limit", "30K Rate", P30k, Download, Toggle,
        "Limits the speed of incoming updates, instead of holding them all, while 30k is on.";
    Slow30k: "30k_slow", "30k Slow", "30K Slow", P30k, Download, Toggle,
        "Makes each incoming 30K packet arrive late instead of blocking it. Packets already waiting still arrive late after you untick it.";
    Super30k: "30k_super", "Super 30k", "Super 30K", P30k, Download, Toggle,
        "Tells the server to stop sending for a while, again and again. It holds no packets itself. Every stall after the first is 1 s shorter than the setting.";
    Ron30k: "30k_ron", "RON 30k", "RON 30K", P30k, Download, Toggle,
        "Holds 30K traffic and flushes it when a packet near the trigger size arrives.";
    AutoJoin: "30k_auto_join", "Auto Join", "Auto Join", P30k, Download, Toggle,
        "Holds 30K traffic from the start packet (or right away) and unticks after the end packet.";
    Timed30k: "30k_timed", "30k Timed Block", "30K Timed", P30k, Download, Toggle,
        "Blocks 30K for the chosen time, then releases it. Press again to stop.";
    Infinite30k: "30k_infinite", "Infinite 30k", "Inf 30K", P30k, Download, Toggle,
        "Tells the server to stop sending for 15 s, lets three packets through, then stops it for 14 s, again and again until you turn it off. It holds no packets itself.";
    FourthDeploy: "30k_4th_deploy", "4th Deploy", "4th Deploy", P30k, Download, Toggle,
        "Runs a timed block, releases briefly, then blocks again. Stops on its own.";
    Reconnect30k: "30k_reconnect", "Reconnect", "Reconnect", P30k, Both, OneShot,
        "Interrupts the instance connection once so the game can reconnect.";
    LoadManipulation: "load_manipulation", "Load Manipulation", "Load", P30k, Download, Toggle,
        "Makes each incoming 30K packet arrive 6 s late, for the set time, so a load plays out differently. Packets already waiting are not released early.";
    ShotSync: "shot_sync", "Shot Sync", "Shot Sync", SwapTriggers, None, Toggle,
        "Arms on its bind. Your next item swap turns 7500 on, and your next shot turns it off.";
    DripFlush: "drip_flush", "Drip Flush", "Drip Flush", SwapTriggers, Upload, Toggle,
        "Arms on its bind. Slows 3074 UL, and sends it all shortly after each item swap.";
    GamePause: "game_pause", "Game Pause", "Pause", Game, None, Toggle,
        "Freezes the game until you turn it off.";

    DialogueSkip: "dialogue_skip", "Dialogue Skip", "Skip", Game, None, Toggle,
        "Waits for a load's dialogue to start, then runs the Skip profile. Times out if nothing arrives.";
    GroundSkate: "ground_skate", "GroundSkate", "Skate", Game, None, OneShot,
        "Presses jump, light attack, jump and air dive in quick succession. Hold a sword, or let it swap to one first.";
    WishWall: "wish_wall", "Wish Wall", "Wish Wall", Game, None, Toggle,
        "Shoots a wish into the wall in Last Wish. Choose the wish and read where to stand under Modules > Wish Wall. Press again, or Esc, to stop.";
    Damage75: "damage_75", "75 Damage", "75 Dmg", Game, None, Toggle,
        "Swaps from Duality to Lorentz Driver in the inventory, aims and shoots, again and again, with 7500 and 3074 UL. Start it with any gun equipped: it equips Duality first. It recognises both guns by itself, also with an ornament. Stops after 5 failures in a row.";
}

impl ModuleId {
    pub const fn id(self) -> &'static str {
        self.info().id
    }

    pub const fn label(self) -> &'static str {
        self.info().label
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|m| m.id() == id)
    }
}

impl Serialize for ModuleId {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for ModuleId {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let id = String::deserialize(de)?;
        Self::from_id(&id).ok_or_else(|| serde::de::Error::custom(format!("unknown module {id}")))
    }
}
