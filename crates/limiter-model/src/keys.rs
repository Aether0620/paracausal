//! Key chords and the actions they can be bound to.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::{ModuleGroup, ModuleId, SwapProfileId, SLOT_COUNT};

/// Keys that must be held together, as the stable names used by
/// `limiter-platform` (`"LControl"`, `"Numpad1"`), sorted and without
/// duplicates. Saved as a JSON list, the same as the platform's `Chord`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Chord(Vec<String>);

impl Chord {
    /// More keys than this cannot be a deliberate chord.
    const MAX_KEYS: usize = 6;

    pub fn new<S: Into<String>>(keys: impl IntoIterator<Item = S>) -> Self {
        let mut keys: Vec<String> = keys.into_iter().map(Into::into).collect();
        keys.retain(|k| !k.trim().is_empty());
        keys.sort();
        keys.dedup();
        keys.truncate(Self::MAX_KEYS);
        Self(keys)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Key names for `limiter-platform`.
    pub fn keys(&self) -> &[String] {
        &self.0
    }

    /// Text for a bind field, such as `Ctrl + Num 1`. Empty if unset.
    pub fn display(&self) -> String {
        let is_modifier = |k: &str| {
            ["Shift", "Control", "Menu", "Win"]
                .iter()
                .any(|m| k.ends_with(m))
        };
        let (modifiers, others): (Vec<_>, Vec<_>) = self.0.iter().partition(|k| is_modifier(k));
        modifiers
            .into_iter()
            .chain(others)
            .map(|k| key_label(k))
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        Vec::<String>::deserialize(de).map(Self::new)
    }
}

/// Short, readable name for a platform key name.
pub fn key_label(name: &str) -> String {
    let label = match name {
        "Multiply" => "Num *",
        "Add" => "Num +",
        "Subtract" => "Num -",
        "Decimal" => "Num .",
        "Divide" => "Num /",
        "MouseLeft" => "Mouse 1",
        "MouseRight" => "Mouse 2",
        "MouseMiddle" => "Mouse 3",
        "MouseX1" => "Mouse 4",
        "MouseX2" => "Mouse 5",
        "Control" | "LControl" => "Ctrl",
        "RControl" => "R Ctrl",
        "Menu" | "LMenu" => "Alt",
        "RMenu" => "R Alt",
        "LShift" => "Shift",
        "RShift" => "R Shift",
        "LWin" => "Win",
        "RWin" => "R Win",
        "Return" => "Enter",
        "Back" => "Backspace",
        "Capital" => "Caps",
        "Escape" => "Esc",
        "Snapshot" => "PrtSc",
        "Scroll" => "ScrLk",
        "PageUp" => "PgUp",
        "PageDown" => "PgDn",
        "Semicolon" => ";",
        "Plus" => "=",
        "Comma" => ",",
        "Minus" => "-",
        "Period" => ".",
        "Slash" => "/",
        "Tilde" => "`",
        "BracketLeft" => "[",
        "Backslash" => "\\",
        "BracketRight" => "]",
        "Quote" => "'",
        other => {
            if let Some(digit) = other.strip_prefix("Numpad") {
                return format!("Num {digit}");
            }
            if let Some(digit) = other.strip_prefix("Key") {
                return digit.to_owned();
            }
            other
        }
    };
    label.to_owned()
}

/// An action listed on the Keybinds page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BindAction {
    /// Toggle a module, or run it if it is one-shot.
    Module(ModuleId),
    ArmTimer,
    PauseTimer,
    ResetTimer,
    ToggleCrosshair,
}

impl BindAction {
    /// Stable name used in saved files.
    pub fn id(self) -> &'static str {
        match self {
            Self::Module(m) => m.id(),
            Self::ArmTimer => "timer_arm",
            Self::PauseTimer => "timer_pause",
            Self::ResetTimer => "timer_reset",
            Self::ToggleCrosshair => "crosshair_toggle",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [
            Self::ArmTimer,
            Self::PauseTimer,
            Self::ResetTimer,
            Self::ToggleCrosshair,
        ]
        .into_iter()
        .find(|a| a.id() == id)
        .or_else(|| ModuleId::from_id(id).map(Self::Module))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Module(m) => m.label(),
            Self::ArmTimer => "Arm Timer",
            Self::PauseTimer => "Pause / Resume",
            Self::ResetTimer => "Reset Timer",
            Self::ToggleCrosshair => "Toggle Crosshair",
        }
    }

    /// Keybinds page sections in order.
    pub fn sections() -> Vec<(&'static str, Vec<Self>)> {
        let mut out: Vec<_> = ModuleGroup::ALL
            .iter()
            .map(|g| (g.label(), g.modules().map(Self::Module).collect()))
            .collect();
        out.push((
            "FIRST INPUT TIMER",
            vec![Self::ArmTimer, Self::PauseTimer, Self::ResetTimer],
        ));
        out.push(("CROSSHAIR", vec![Self::ToggleCrosshair]));
        out
    }
}

/// Bindings of one keybind profile. Unset actions are absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Binds(BTreeMap<BindAction, Chord>);

impl Binds {
    pub fn get(&self, action: BindAction) -> Option<&Chord> {
        self.0.get(&action)
    }

    /// Sets a binding. An empty chord clears it.
    pub fn set(&mut self, action: BindAction, chord: Chord) {
        if chord.is_empty() {
            self.0.remove(&action);
        } else {
            self.0.insert(action, chord);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (BindAction, &Chord)> {
        self.0.iter().map(|(a, c)| (*a, c))
    }
}

impl Serialize for Binds {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.collect_map(self.0.iter().map(|(a, c)| (a.id(), c)))
    }
}

impl<'de> Deserialize<'de> for Binds {
    /// Drops unknown actions and unreadable chords.
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let mut out = Self::default();
        for (id, chord) in BTreeMap::<String, Value>::deserialize(de)? {
            if let (Some(action), Ok(chord)) =
                (BindAction::from_id(&id), serde_json::from_value(chord))
            {
                out.set(action, chord);
            }
        }
        Ok(out)
    }
}

/// One of Destiny's own keys, which the app presses. Never a hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GameKey {
    Inventory,
    Loadouts,
    Jump,
    LightAttack,
    AirDive,
    Kinetic,
    Energy,
    Power,
    Shoot,
    Reload,
    Forward,
    Back,
}

impl GameKey {
    pub const ALL: [Self; 12] = [
        Self::Inventory,
        Self::Loadouts,
        Self::Jump,
        Self::LightAttack,
        Self::AirDive,
        Self::Kinetic,
        Self::Energy,
        Self::Power,
        Self::Shoot,
        Self::Reload,
        Self::Forward,
        Self::Back,
    ];

    /// Those that GroundSkate can press.
    pub const GROUND_SKATE: [Self; 6] = [
        Self::Jump,
        Self::LightAttack,
        Self::AirDive,
        Self::Kinetic,
        Self::Energy,
        Self::Power,
    ];

    /// Those that Wish Wall can press.
    pub const WISH_WALL: [Self; 4] = [Self::Shoot, Self::Reload, Self::Forward, Self::Back];

    fn id(self) -> &'static str {
        match self {
            Self::Inventory => "game_inventory",
            Self::Loadouts => "game_loadouts",
            Self::Jump => "game_jump",
            Self::LightAttack => "game_light_attack",
            Self::AirDive => "game_air_dive",
            Self::Kinetic => "game_kinetic",
            Self::Energy => "game_energy",
            Self::Power => "game_power",
            Self::Shoot => "game_shoot",
            Self::Reload => "game_reload",
            Self::Forward => "game_forward",
            Self::Back => "game_back",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Inventory => "Inventory",
            Self::Loadouts => "Loadouts",
            Self::Jump => "Jump",
            Self::LightAttack => "Light attack",
            Self::AirDive => "Air dive",
            Self::Kinetic => "Kinetic weapon",
            Self::Energy => "Energy weapon",
            Self::Power => "Power weapon",
            Self::Shoot => "Fire",
            Self::Reload => "Reload",
            Self::Forward => "Move forward",
            Self::Back => "Move backward",
        }
    }
}

/// Something a chord can be captured for, or fired by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyTarget {
    /// An action in the active keybind profile.
    Bind(BindAction),
    /// The bind that starts a swap profile.
    Swap(SwapProfileId),
    /// The bind that equips one loadout. Zero-based.
    QuickSwap(u8),
    /// A key that the game uses. Only captured, never registered as a hotkey.
    Game(GameKey),
}

impl KeyTarget {
    /// Stable id for registering a hotkey.
    pub fn id(self) -> String {
        match self {
            Self::Bind(action) => action.id().to_owned(),
            Self::Swap(SwapProfileId::Numbered(i)) => format!("swap_{i}"),
            Self::Swap(SwapProfileId::Skip) => "swap_skip".to_owned(),
            Self::QuickSwap(i) => format!("quick_swap_{i}"),
            Self::Game(key) => key.id().to_owned(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        SwapProfileId::ALL
            .into_iter()
            .map(Self::Swap)
            .chain(GameKey::ALL.map(Self::Game))
            .chain((0..SLOT_COUNT as u8).map(Self::QuickSwap))
            .find(|t| t.id() == id)
            .or_else(|| BindAction::from_id(id).map(Self::Bind))
    }
}
