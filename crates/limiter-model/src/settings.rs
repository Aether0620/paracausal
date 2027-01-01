//! Everything the user can edit.
//!
//! Defaults follow BobLimt's. Those marked
//! "chosen" are ours, because BobLimt's value is not known.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::loose::settings;
use crate::{BindAction, Binds, Chord, GameKey, KeyTarget, ModuleId, Port, ScreenRect};

/// Loadout slots per swap profile.
pub const SLOT_COUNT: usize = 20;
/// Numbered swap profiles, not counting Skip.
pub const SWAP_PROFILE_COUNT: usize = 5;
/// Version of the settings file. Raise it when a default changes, and replace
/// the old one in `Settings::migrate`.
const VERSION: u32 = 4;
/// The wishes of Wish Wall, in the order of [`WishWallSettings::wish`].
pub const WISHES: [&str; 14] = [
    "Ethereal Key (once per account)",
    "Glittering Key chest",
    "Numbers of Power emblem",
    "Go to Shuro Chi",
    "Go to Morgeth",
    "Go to the Vault",
    "Go to Riven",
    "Hope for the Future (song)",
    "Failsafe voice lines",
    "Drifter voice lines",
    "Party effect",
    "Head effect",
    "Petra's Run",
    "Corrupted Eggs",
];
/// Smallest and largest size of an overlay widget, which comes on top of the
/// size that follows from the game's resolution.
pub const WIDGET_SCALE: (f32, f32) = (0.75, 1.75);
/// Most keybind profiles a user can have.
pub const MAX_KEYBIND_PROFILES: usize = 8;
/// Smallest and largest movement of the dot on the inputs overlay's mouse pad.
pub const PAD_SENSITIVITY: (f32, f32) = (0.1, 5.0);
/// Most characters of a custom key label in the inputs overlay.
pub const MAX_LABEL_CHARS: usize = 8;
/// Most custom key labels.
pub const MAX_LABELS: usize = 128;

/// An opaque colour, saved as `"#RRGGBB"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().trim_start_matches('#');
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        Some(Self((n >> 16) as u8, (n >> 8) as u8, n as u8))
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let text = String::deserialize(de)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("expected #RRGGBB"))
    }
}

/// A captured screen pixel, in physical screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelPoint {
    pub x: i32,
    pub y: i32,
    pub color: Rgb,
}

macro_rules! choice {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident),* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($(#[$variant_meta])* $variant),* }
    };
}

choice!(DialogueTrigger {
    Packet,
    Screen,
    /// Whichever comes first.
    Either
});
choice!(
    /// What ends a swap run.
    SwapEnd {
        Swaps,
        Time,
        /// The game has sent enough loadouts.
        Sent
    }
);
choice!(SwapOrder { Slots, Custom });
choice!(
    /// What the next click of a swap waits for.
    SwapPace {
        /// The game has sent the loadout.
        Sent,
        /// The server has confirmed it as well.
        Applied,
        /// Only the click delay.
        Fixed
    }
);
choice!(BadgePosition { Default, Custom });
choice!(
    /// Weapon slot to change to after the sword.
    OffSword { Kinetic, Energy }
);
choice!(CrosshairStyle { Dot, Plus, Custom });
choice!(ImageFit {
    /// Keep proportions and fill the window, cropping the overflow.
    Layover,
    /// Stretch to the window size.
    Resize
});

choice!(
    /// What the inputs overlay shows.
    InputLayout {
        /// The pressed keys, each on its own chip.
        Keys,
        Destiny,
        WasdMouse,
        Mouse,
        Full
    }
);

impl InputLayout {
    pub const ALL: [Self; 5] = [
        Self::Keys,
        Self::Destiny,
        Self::WasdMouse,
        Self::Mouse,
        Self::Full,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Keys => "Pressed keys",
            Self::Destiny => "Destiny",
            Self::WasdMouse => "WASD + mouse",
            Self::Mouse => "Mouse",
            Self::Full => "Full",
        }
    }
}

/// Own labels for keys of the inputs overlay, by platform key name. Entries
/// that are not text are dropped. `Debug` leaves out the keys.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct KeyLabels(pub BTreeMap<String, String>);

impl fmt::Debug for KeyLabels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyLabels({})", self.0.len())
    }
}

impl<'de> Deserialize<'de> for KeyLabels {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, serde_json::Value>::deserialize(de)?;
        let labels = raw.into_iter().filter_map(|(key, label)| {
            let label = label.as_str()?.chars().take(MAX_LABEL_CHARS);
            let label: String = label.collect();
            (!label.trim().is_empty()).then_some((key, label))
        });
        Ok(Self(labels.take(MAX_LABELS).collect()))
    }
}

settings! {
    /// What the inputs overlay shows. Its place, size and colours are those of
    /// [`OverlaySettings::key_display`].
    pub struct InputsSettings {
        layout: InputLayout = InputLayout::Keys;
        /// For layouts with a mouse.
        mouse_pad: bool = true;
        /// For layouts with a mouse.
        wheel: bool = true;
        /// Short fades, and a dot that glides back.
        transitions: bool = true;
        pad_sensitivity: f32 = 1.0, in PAD_SENSITIVITY.0, PAD_SENSITIVITY.1;
        labels: KeyLabels = KeyLabels::default();
    }
}

settings! {
    /// Buffering options shared by 3074 and 27K.
    pub struct HoldSettings {
        buffering: bool = true; // chosen
        auto_resync: bool = true; // chosen
    }
}

settings! {
    pub struct Settings3074 {
        hold: HoldSettings = HoldSettings::default();
        /// Gap between packets for 3074 DL Slow. Chosen; timing to tune.
        slow_dl_ms: u32 = 1000, in 10, 10_000;
        /// Gap between packets for 3074 UL Slow. Chosen; timing to tune.
        slow_ul_ms: u32 = 1000, in 10, 10_000;
    }
}

settings! {
    pub struct Settings7500 {
        /// 0 = off.
        auto_untick_secs: f32 = 0.0, in 0, 600;
        /// "Release before error".
        release_before_error: bool = true; // chosen
        /// Block 3074 upload for a moment when 7500 is unticked while aiming.
        smooth_release: bool = false;
        /// 75 Damage: the time from the inventory key that closes the inventory to
        /// the untick of 7500. The shot comes 50 ms before it.
        damage_75_untick_ms: u32 = 1500, in 700, 3000;
    }
}

settings! {
    pub struct Settings30k {
        replay: bool = true; // chosen
        /// 0 = off.
        auto_untick_secs: f32 = 0.0, in 0, 600;
        /// Speed for 30k Rate Limit, in bytes per second. Chosen.
        rate_limit_bps: u32 = 125_000, in 1_000, 10_000_000;
        /// How late 30k Slow makes incoming traffic.
        slow_delay_secs: f32 = 6.0, in 0.1, 60.0;
    }
}

settings! {
    pub struct Ron30kSettings {
        /// 0 = never flush by itself.
        trigger_size: u32 = 718, in 0, 65_535;
        tolerance: u32 = 20, in 0, 2_000;
    }
}

settings! {
    pub struct AutoJoinSettings {
        /// 0 = hold right away.
        start_size: u32 = 0, in 0, 65_535;
        start_tolerance: u32 = 20, in 0, 2_000;
        /// 0 = no end packet.
        end_size: u32 = 0, in 0, 65_535;
        end_tolerance: u32 = 20, in 0, 2_000;
        untick_delay_ms: u32 = 0, in 0, 60_000;
    }
}

settings! {
    pub struct LoadManipulationSettings {
        duration_secs: f32 = 3.0, in 0.1, 120.0;
        auto_every_load: bool = false;
        keepalives: bool = false;
    }
}

settings! {
    /// Delays packets of certain sizes on one port by a random time.
    pub struct SizeFilterSettings => SizeFilterSettings::repair {
        on: bool = false;
        /// Payload bytes.
        min_size: u32 = 0, in 0, 65_535;
        /// 0 = the filter is not set up and does nothing.
        max_size: u32 = 0, in 0, 65_535;
        /// Delay the packets outside the range instead.
        invert: bool = false;
        // The values seen in Dark's settings file.
        random_min_ms: u32 = 200, in 0, 60_000;
        random_max_ms: u32 = 800, in 0, 60_000;
    }
}

impl SizeFilterSettings {
    fn repair(&mut self) {
        if self.max_size != 0 {
            self.max_size = self.max_size.max(self.min_size);
        }
        self.random_max_ms = self.random_max_ms.max(self.random_min_ms);
    }
}

settings! {
    pub struct SizeFilters {
        p3074: SizeFilterSettings = SizeFilterSettings::default();
        p27k: SizeFilterSettings = SizeFilterSettings::default();
        p30k: SizeFilterSettings = SizeFilterSettings::default();
        p7500: SizeFilterSettings = SizeFilterSettings::default();
    }
}

impl SizeFilters {
    pub fn get(&self, port: Port) -> &SizeFilterSettings {
        match port {
            Port::P3074 => &self.p3074,
            Port::P27k => &self.p27k,
            Port::P30k => &self.p30k,
            Port::P7500 => &self.p7500,
        }
    }

    pub fn get_mut(&mut self, port: Port) -> &mut SizeFilterSettings {
        match port {
            Port::P3074 => &mut self.p3074,
            Port::P27k => &mut self.p27k,
            Port::P30k => &mut self.p30k,
            Port::P7500 => &mut self.p7500,
        }
    }
}

settings! {
    pub struct DialogueSkipSettings {
        /// Start by itself on every new instance connection.
        enabled: bool = false;
        /// Without a packet size, `Packet` cannot run and `Either` only watches
        /// the screen.
        trigger: DialogueTrigger = DialogueTrigger::Packet; // chosen
        watch_secs: f32 = 20.0, in 1, 300;
        auto_focus: bool = false;
        /// Size of the incoming 30K packet that starts the dialogue. 0 = not set.
        packet_size: u32 = 114, in 0, 65_535;
        packet_tolerance: u32 = 0, in 0, 2_000;
        /// Wait after a load starts before watching.
        load_delay_ms: u32 = 2000, in 0, 60_000;
        /// Wait between the trigger and the swap.
        trigger_delay_ms: u32 = 0, in 0, 60_000;
        /// How long to wait for Destiny to be in front.
        focus_timeout_secs: f32 = 5.0, in 1, 120; // chosen
        /// The screen counts as black up to this brightness, of 255.
        black_level: u32 = 16, in 0, 255;
        /// Black readings needed in a row.
        black_samples: u32 = 2, in 1, 100; // chosen
    }
}

settings! {
    /// Keys to use instead of the ones in Destiny's settings file. Each is one
    /// key, or empty to use Destiny's.
    pub struct DestinyKeySettings => DestinyKeySettings::repair {
        jump: Chord = Chord::default();
        light_attack: Chord = Chord::default();
        air_dive: Chord = Chord::default();
        kinetic: Chord = Chord::default();
        energy: Chord = Chord::default();
        power: Chord = Chord::default();
        shoot: Chord = Chord::default();
        reload: Chord = Chord::default();
        forward: Chord = Chord::default();
        back: Chord = Chord::default();
    }
}

impl DestinyKeySettings {
    fn repair(&mut self) {
        for chord in [
            &mut self.jump,
            &mut self.light_attack,
            &mut self.air_dive,
            &mut self.kinetic,
            &mut self.energy,
            &mut self.power,
            &mut self.shoot,
            &mut self.reload,
            &mut self.forward,
            &mut self.back,
        ] {
            if chord.keys().len() > 1 {
                *chord = Chord::default();
            }
        }
    }
}

settings! {
    /// Dark's defaults.
    pub struct GroundSkateSettings {
        swap_to_sword: bool = false;
        swap_off_sword: bool = false;
        swap_off_to: OffSword = OffSword::Kinetic;
    }
}

settings! {
    pub struct WishWallSettings {
        /// Position in [`WISHES`], from 1. 0 = not chosen.
        wish: u32 = 0, in 0, 14;
        /// The mouse sensitivity set in Destiny, 1 to 100. 0 = not set.
        sensitivity: u32 = 0, in 0, 100;
        speed: u32 = 2, in 1, 3;
        step_on_plate: bool = false;
    }
}

settings! {
    /// The Modules page.
    pub struct ModuleSettings {
        p3074: Settings3074 = Settings3074::default();
        p27k: HoldSettings = HoldSettings::default();
        p7500: Settings7500 = Settings7500::default();
        p30k: Settings30k = Settings30k::default();
        ron_30k: Ron30kSettings = Ron30kSettings::default();
        auto_join: AutoJoinSettings = AutoJoinSettings::default();
        load_manipulation: LoadManipulationSettings = LoadManipulationSettings::default();
        dialogue_skip: DialogueSkipSettings = DialogueSkipSettings::default();
        size_filters: SizeFilters = SizeFilters::default();
        ground_skate: GroundSkateSettings = GroundSkateSettings::default();
        wish_wall: WishWallSettings = WishWallSettings::default();
        destiny_keys: DestinyKeySettings = DestinyKeySettings::default();
    }
}

/// One of the swap profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SwapProfileId {
    /// Zero-based index of profiles 1-5.
    Numbered(u8),
    /// The profile Dialogue Skip runs.
    Skip,
}

impl SwapProfileId {
    pub const ALL: [Self; SWAP_PROFILE_COUNT + 1] = [
        Self::Numbered(0),
        Self::Numbered(1),
        Self::Numbered(2),
        Self::Numbered(3),
        Self::Numbered(4),
        Self::Skip,
    ];

    /// Button text: `1` to `5`, or `Skip`.
    pub fn label(self) -> String {
        match self {
            Self::Numbered(i) => (i + 1).to_string(),
            Self::Skip => "Skip".to_owned(),
        }
    }
}

settings! {
    pub struct LoadoutSlot {
        enabled: bool = false;
        /// Where to click for this loadout.
        point: Option<PixelPoint> = None;
    }
}

settings! {
    pub struct SwapProfile => SwapProfile::repair {
        bind: Chord = Chord::default();
        end_on: SwapEnd = SwapEnd::Swaps; // chosen
        swap_count: u32 = 20, in 1, 999;
        /// Run length when `end_on` is `Time`.
        duration_ms: u32 = 2000, in 50, 120_000; // chosen
        /// Loadouts to send when `end_on` is `Sent`.
        sent_count: u32 = 10, in 1, 999; // chosen
        /// Time limit when `end_on` is `Sent`.
        at_most_ms: u32 = 2000, in 50, 120_000;
        pace: SwapPace = SwapPace::Sent;
        /// The shortest time between clicks, or the only one with a fixed pace.
        click_delay_ms: u32 = 25, in 0, 5_000;
        /// Before each click, wait up to 50 ms for the watch point to change.
        advanced_delay: bool = true;
        /// Show swap progress on the overlay.
        swap_counter: bool = true;
        /// Pixel that changes colour on a gear swap.
        watch_point: Option<PixelPoint> = None;
        /// Difference in a colour channel that counts as a change, of 255.
        watch_tolerance: u32 = 12, in 0, 255; // chosen

        order: SwapOrder = SwapOrder::Slots; // chosen
        /// Slots 1-20 in click order, used when `order` is `Custom`.
        custom_order: Vec<u8> = Vec::new();
        /// Slot 1-20, 0 = off.
        ending_loadout: u32 = 1, in 0, 20;
        /// Clicks on the ending loadout after the sequence.
        ending_clicks: u32 = 8, in 0, 50;
        reserve_ending: bool = true; // chosen
        close_inventory: bool = true; // chosen
        /// Always [`SLOT_COUNT`] long.
        slots: Vec<LoadoutSlot> = vec![LoadoutSlot::default(); SLOT_COUNT];

        // Ports held while the swap runs. The Skip profile never holds any.
        /// 3074 upload.
        port_3074: bool = true; // chosen
        /// 3074 download.
        port_3074_dl: bool = false;
        /// 27K upload.
        port_27k: bool = false;
        /// 27K download.
        port_27k_dl: bool = false;
        /// Turn buffering off on the held ports, so that blocked packets are
        /// dropped, and back on afterwards.
        disable_buffering: bool = false;

        /// "Inventory settle": wait after the inventory key.
        menu_settle_ms: u32 = 100, in 0, 10_000;
        /// "Loadout settle": wait after the loadout menu keys, before the
        /// first click.
        loadout_settle_ms: u32 = 150, in 0, 10_000;
        /// How long each click is held. BobLimt uses half the click delay.
        click_confirm_ms: u32 = 12, in 0, 5_000;
        /// Before a click, wait for the slot's border to turn white. Gives up
        /// after 60 ms.
        hover_confirm: bool = false; // chosen
        /// After a click, click again until the slot flashes white. Gives up
        /// after 300 ms.
        equip_confirm: bool = false; // chosen
        /// "UL untick delay": how long uploads stay held after the sequence.
        release_delay_ms: u32 = 500, in 0, 10_000;
        /// "DL extra delay": how much longer downloads stay held after that.
        extra_delay_dl_ms: u32 = 0, in 0, 10_000;
    }
}

impl SwapProfile {
    fn repair(&mut self) {
        self.slots.resize_with(SLOT_COUNT, LoadoutSlot::default);
        self.custom_order
            .retain(|slot| (1..=SLOT_COUNT as u8).contains(slot));
        self.custom_order.truncate(200);
    }
}

/// A position in the game window, in pixels from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPoint {
    pub x: i32,
    pub y: i32,
}

/// Loadout slots that were recognised on the screen the last time. Swaps look
/// for them there first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundSlots {
    /// [`FoundSlots::VERSION`] when they were found.
    pub version: u32,
    /// Size of the game window. They are only right for exactly this one.
    pub width: u32,
    pub height: u32,
    /// Slots 1, 2, 3 and so on.
    pub points: Vec<WindowPoint>,
}

impl FoundSlots {
    /// The same as in the macro that finds them.
    pub const VERSION: u32 = 1;

    /// Whether they are for a window of this size. It may have moved.
    pub fn fits(&self, window: ScreenRect) -> bool {
        (self.width, self.height) == (window.width, window.height)
    }

    /// How many slots are side by side. They are in rows from left to right.
    pub fn columns(&self) -> usize {
        let next_row = self.points.windows(2).position(|p| p[1].x <= p[0].x);
        next_row.map_or(self.points.len(), |last| last + 1)
    }

    fn is_valid(&self) -> bool {
        const SIZES: std::ops::RangeInclusive<u32> = 200..=16_384;
        let inside = |at: i32, size: u32| u32::try_from(at).is_ok_and(|at| at < size);
        let mut points = self.points.iter();
        self.version == Self::VERSION
            && SIZES.contains(&self.width)
            && SIZES.contains(&self.height)
            && (1..=SLOT_COUNT).contains(&self.points.len())
            && points.all(|p| inside(p.x, self.width) && inside(p.y, self.height))
    }
}

settings! {
    pub struct SwapSettings => SwapSettings::repair {
        /// Always [`SWAP_PROFILE_COUNT`] long.
        profiles: Vec<SwapProfile> = vec![SwapProfile::default(); SWAP_PROFILE_COUNT];
        skip: SwapProfile = SwapProfile::default();
        /// Destiny's inventory key. Always one key.
        inventory_key: Chord = Chord::new(["F1"]);
        /// Destiny's key for opening loadouts from the inventory. Always one
        /// key.
        loadout_key: Chord = Chord::new(["Left"]);
        /// For all profiles. `None` until they were recognised once.
        found_slots: Option<FoundSlots> = None;
    }
}

impl SwapSettings {
    fn repair(&mut self) {
        // Clicks must not go just anywhere.
        self.found_slots = self.found_slots.take().filter(FoundSlots::is_valid);
    }

    pub fn get(&self, id: SwapProfileId) -> &SwapProfile {
        match id {
            SwapProfileId::Numbered(i) => {
                &self.profiles[usize::from(i).min(SWAP_PROFILE_COUNT - 1)]
            }
            SwapProfileId::Skip => &self.skip,
        }
    }

    pub fn get_mut(&mut self, id: SwapProfileId) -> &mut SwapProfile {
        match id {
            SwapProfileId::Numbered(i) => {
                &mut self.profiles[usize::from(i).min(SWAP_PROFILE_COUNT - 1)]
            }
            SwapProfileId::Skip => &mut self.skip,
        }
    }
}

settings! {
    pub struct KeybindProfile {
        name: String = "Profile 1".to_owned();
        // No binds by default (chosen), so nothing fires until the user asks.
        binds: Binds = Binds::default();
    }
}

settings! {
    pub struct KeybindSettings {
        /// Index into `profiles`.
        active: usize = 0;
        /// Never empty.
        profiles: Vec<KeybindProfile> = vec![KeybindProfile::default()];
    }
}

impl KeybindSettings {
    pub fn active(&self) -> &KeybindProfile {
        &self.profiles[self.active.min(self.profiles.len() - 1)]
    }

    pub fn active_mut(&mut self) -> &mut KeybindProfile {
        let index = self.active.min(self.profiles.len() - 1);
        &mut self.profiles[index]
    }
}

settings! {
    /// Placement and look of one overlay widget.
    pub struct WidgetSettings {
        enabled: bool = true;
        /// Position in the free space of the screen: 0 = left, 1 = right.
        x: f32 = 0.5, in 0, 1;
        /// 0 = top, 1 = bottom.
        y: f32 = 0.5, in 0, 1;
        scale: f32 = 1.0, in WIDGET_SCALE.0, WIDGET_SCALE.1;
        opacity: f32 = 1.0, in 0.1, 1.0;
        /// Instead of the overlay's colour.
        color: Option<Rgb> = None;
        /// Instead of the overlay's background colour.
        background_color: Option<Rgb> = None;
    }
}

fn widget(enabled: bool, x: f32, y: f32) -> WidgetSettings {
    WidgetSettings {
        enabled,
        x,
        y,
        ..WidgetSettings::default()
    }
}

/// A movable overlay widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WidgetId {
    Badges,
    ActivityTimer,
    RunTimer,
    FirstInputTimer,
    NetMonitor,
    KeyDisplay,
    MacroStatus,
    Notifications,
    NowPlaying,
}

impl WidgetId {
    pub const ALL: [Self; 9] = [
        Self::Badges,
        Self::ActivityTimer,
        Self::RunTimer,
        Self::FirstInputTimer,
        Self::NetMonitor,
        Self::KeyDisplay,
        Self::MacroStatus,
        Self::Notifications,
        Self::NowPlaying,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Badges => "Module badges",
            Self::ActivityTimer => "Activity timer",
            Self::RunTimer => "Run timer",
            Self::FirstInputTimer => "First input timer",
            Self::NetMonitor => "Net monitor",
            Self::KeyDisplay => "Inputs",
            Self::MacroStatus => "Macro status",
            Self::Notifications => "Notifications",
            Self::NowPlaying => "Now playing",
        }
    }
}

settings! {
    pub struct OverlaySettings {
        /// Master switch: the eye button.
        visible: bool = true;
        /// Show even while Destiny is not in front.
        always_visible: bool = false;
        hide_from_recordings: bool = false;
        /// Of texts, icons and times. `None` = the app's accent, and white texts.
        color: Option<Rgb> = None;
        /// Behind every widget.
        background_color: Rgb = Rgb(0x0E, 0x0F, 0x11);
        background_opacity: f32 = 0.9, in 0, 1; // chosen
        app_icon: bool = false;

        // Positions are chosen.
        badges: WidgetSettings = widget(true, 0.5, 0.02);
        activity_timer: WidgetSettings = widget(true, 0.01, 0.02);
        /// `enabled` also turns the timer itself on, even while the overlay is hidden.
        run_timer: WidgetSettings = widget(false, 0.01, 0.08);
        /// The same, and its binds.
        first_input_timer: WidgetSettings = widget(false, 0.01, 0.14);
        net_monitor: WidgetSettings = widget(false, 0.99, 0.15);
        key_display: WidgetSettings = widget(false, 0.99, 0.8);
        macro_status: WidgetSettings = widget(true, 0.5, 0.09);
        notifications: WidgetSettings = widget(true, 0.99, 0.02);
        now_playing: WidgetSettings = widget(false, 0.01, 0.8);

        inputs: InputsSettings = InputsSettings::default();
        now_playing_cover: bool = true;
        now_playing_progress: bool = true;
        now_playing_hide_paused: bool = false;
        badge_position: BadgePosition = BadgePosition::Default; // chosen
        /// Only used with the default position.
        show_inactive: bool = false;
        badge_icons: bool = false;
        direction_arrows: bool = true; // chosen
        active_time: bool = true; // chosen
    }
}

impl OverlaySettings {
    pub fn widget(&self, id: WidgetId) -> &WidgetSettings {
        match id {
            WidgetId::Badges => &self.badges,
            WidgetId::ActivityTimer => &self.activity_timer,
            WidgetId::RunTimer => &self.run_timer,
            WidgetId::FirstInputTimer => &self.first_input_timer,
            WidgetId::NetMonitor => &self.net_monitor,
            WidgetId::KeyDisplay => &self.key_display,
            WidgetId::MacroStatus => &self.macro_status,
            WidgetId::Notifications => &self.notifications,
            WidgetId::NowPlaying => &self.now_playing,
        }
    }

    pub fn widget_mut(&mut self, id: WidgetId) -> &mut WidgetSettings {
        match id {
            WidgetId::Badges => &mut self.badges,
            WidgetId::ActivityTimer => &mut self.activity_timer,
            WidgetId::RunTimer => &mut self.run_timer,
            WidgetId::FirstInputTimer => &mut self.first_input_timer,
            WidgetId::NetMonitor => &mut self.net_monitor,
            WidgetId::KeyDisplay => &mut self.key_display,
            WidgetId::MacroStatus => &mut self.macro_status,
            WidgetId::Notifications => &mut self.notifications,
            WidgetId::NowPlaying => &mut self.now_playing,
        }
    }
}

settings! {
    pub struct CrosshairSettings {
        enabled: bool = false;
        /// While Windows shows a mouse pointer over Destiny.
        hide_in_menus: bool = true;
        style: CrosshairStyle = CrosshairStyle::Dot; // chosen
        color: Rgb = Rgb(0x00, 0xFF, 0x7F); // chosen
        outline: bool = true; // chosen
        /// Pixels: dot diameter, or arm length of the plus.
        size: u32 = 5, in 1, 50;
        thickness: u32 = 2, in 1, 10;
        gap: u32 = 3, in 0, 20;
        /// Longest side of the custom image, in pixels.
        image_size: u32 = 64, in 8, 512; // chosen
        opacity: f32 = 1.0, in 0.05, 1.0;
        /// Path of the custom image.
        image: Option<String> = None;
    }
}

/// Image path per module. Modules this build does not know are dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BadgeIcons(pub BTreeMap<ModuleId, String>);

impl<'de> Deserialize<'de> for BadgeIcons {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, serde_json::Value>::deserialize(de)?;
        let known = raw
            .into_iter()
            .filter_map(|(id, path)| Some((ModuleId::from_id(&id)?, path.as_str()?.to_owned())));
        Ok(Self(known.collect()))
    }
}

settings! {
    pub struct GeneralSettings {
        /// Hotkeys also work while Destiny is not in front.
        background_binds: bool = false;
        accent: Rgb = Rgb(0x0A, 0xAF, 0x97);
        /// Behind the cards of the main window.
        background_color: Rgb = Rgb(0x0E, 0x0F, 0x11);
        /// Path of the window background image. Hides the colour.
        background: Option<String> = None;
        background_fit: ImageFit = ImageFit::Resize; // chosen
        /// Path of the sound played when a module is ticked.
        tick_sound: Option<String> = None;
        /// Percent.
        volume: u32 = 30, in 0, 100; // chosen
        /// Custom badge image per module.
        badge_icons: BadgeIcons = BadgeIcons::default();
        /// Look up the activity, fireteam and runs at Bungie. The API key is not
        /// a setting: it must not get into this file or its backups.
        bungie_lookups: bool = false;
        /// The user's `Name#1234`, for these lookups.
        bungie_name: String = String::new();
        /// Leave runs that were not completed out of the recent ones.
        completed_runs_only: bool = false;
        /// Keep a log of what was turned on and off.
        traffic_log: bool = true; // chosen
        /// Write what the app does to a file, for tests in the game.
        test_log: bool = false;
        /// Only the icons of the pages, without their names.
        sidebar_collapsed: bool = false; // chosen
    }
}

settings! {
    /// The whole saved configuration.
    pub struct Settings => Settings::repair, Settings::migrate {
        /// Of the file. Missing in files from before version 2.
        version: u32 = VERSION;
        modules: ModuleSettings = ModuleSettings::default();
        swaps: SwapSettings = SwapSettings::default();
        keybinds: KeybindSettings = KeybindSettings::default();
        overlay: OverlaySettings = OverlaySettings::default();
        crosshair: CrosshairSettings = CrosshairSettings::default();
        general: GeneralSettings = GeneralSettings::default();
    }
}

impl Settings {
    /// Changes the values of a file from an older version. It is saved as one of
    /// this version. If a default changes, replace the old one here.
    fn migrate(file: &mut serde_json::Map<String, serde_json::Value>) {
        let version = file.remove("version").and_then(|v| v.as_u64());
        if version.is_none_or(|version| version < 3) {
            // These timers had a second switch in `general`, and both had to be on.
            for timer in ["run_timer", "first_input_timer"] {
                let general = file.get("general").and_then(|g| g.get(timer));
                if general.and_then(|on| on.as_bool()) == Some(true) {
                    continue;
                }
                let widget = file.get_mut("overlay").and_then(|o| o.get_mut(timer));
                if let Some(widget) = widget {
                    if !widget.is_object() {
                        *widget = serde_json::json!({});
                    }
                    widget["enabled"] = false.into();
                }
            }
        }
        if version.is_none_or(|version| version < 4) {
            // There was no switch. Who had set a name wanted the lookups.
            let general = file.get_mut("general").and_then(|g| g.as_object_mut());
            if let Some(general) = general {
                let name = general.get("bungie_name").and_then(|name| name.as_str());
                let named = name.is_some_and(|name| !name.trim().is_empty());
                general
                    .entry("bungie_lookups")
                    .or_insert_with(|| named.into());
            }
        }
    }

    fn repair(&mut self) {
        self.swaps
            .profiles
            .resize_with(SWAP_PROFILE_COUNT, SwapProfile::default);
        for key in [GameKey::Inventory, GameKey::Loadouts] {
            if self.game_key(key).keys().len() != 1 {
                self.reset_game_key(key);
            }
        }
        let keybinds = &mut self.keybinds;
        keybinds.profiles.truncate(MAX_KEYBIND_PROFILES);
        if keybinds.profiles.is_empty() {
            keybinds.profiles.push(KeybindProfile::default());
        }
        keybinds.active = keybinds.active.min(keybinds.profiles.len() - 1);
    }

    /// Applies the same clamping and repairs as loading from a file.
    pub fn sanitize(&mut self) {
        if let Ok(value) = serde_json::to_value(&*self) {
            if let Ok(clean) = serde_json::from_value(value) {
                *self = clean;
            }
        }
    }

    /// The key the user has set for one of Destiny's keys. Empty = the one in
    /// Destiny's settings file. Inventory and loadouts are always set.
    pub fn game_key(&self, key: GameKey) -> &Chord {
        let keys = &self.modules.destiny_keys;
        match key {
            GameKey::Inventory => &self.swaps.inventory_key,
            GameKey::Loadouts => &self.swaps.loadout_key,
            GameKey::Jump => &keys.jump,
            GameKey::LightAttack => &keys.light_attack,
            GameKey::AirDive => &keys.air_dive,
            GameKey::Kinetic => &keys.kinetic,
            GameKey::Energy => &keys.energy,
            GameKey::Power => &keys.power,
            GameKey::Shoot => &keys.shoot,
            GameKey::Reload => &keys.reload,
            GameKey::Forward => &keys.forward,
            GameKey::Back => &keys.back,
        }
    }

    fn game_key_mut(&mut self, key: GameKey) -> &mut Chord {
        let keys = &mut self.modules.destiny_keys;
        match key {
            GameKey::Inventory => &mut self.swaps.inventory_key,
            GameKey::Loadouts => &mut self.swaps.loadout_key,
            GameKey::Jump => &mut keys.jump,
            GameKey::LightAttack => &mut keys.light_attack,
            GameKey::AirDive => &mut keys.air_dive,
            GameKey::Kinetic => &mut keys.kinetic,
            GameKey::Energy => &mut keys.energy,
            GameKey::Power => &mut keys.power,
            GameKey::Shoot => &mut keys.shoot,
            GameKey::Reload => &mut keys.reload,
            GameKey::Forward => &mut keys.forward,
            GameKey::Back => &mut keys.back,
        }
    }

    fn reset_game_key(&mut self, key: GameKey) {
        *self.game_key_mut(key) = Self::default().game_key(key).clone();
    }

    /// The chord set for `target`, using the active keybind profile.
    pub fn chord(&self, target: KeyTarget) -> Option<&Chord> {
        match target {
            KeyTarget::Bind(action) => self.keybinds.active().binds.get(action),
            KeyTarget::Swap(id) => Some(&self.swaps.get(id).bind).filter(|c| !c.is_empty()),
            KeyTarget::Game(key) => Some(self.game_key(key)).filter(|c| !c.is_empty()),
        }
    }

    /// Sets or, with an empty chord, clears the chord for `target`. A game key
    /// is reset instead of cleared, and ignores chords of several keys.
    pub fn set_chord(&mut self, target: KeyTarget, chord: Chord) {
        match target {
            KeyTarget::Bind(action) => self.keybinds.active_mut().binds.set(action, chord),
            KeyTarget::Swap(id) => self.swaps.get_mut(id).bind = chord,
            KeyTarget::Game(key) => match chord.keys().len() {
                0 => self.reset_game_key(key),
                1 => *self.game_key_mut(key) = chord,
                _ => {}
            },
        }
    }

    /// Every hotkey the app should register now. Timer binds are left out
    /// while the first input timer is off.
    pub fn hotkeys(&self) -> Vec<(KeyTarget, Chord)> {
        let timer_binds = [
            BindAction::ArmTimer,
            BindAction::PauseTimer,
            BindAction::ResetTimer,
        ];
        let binds = self
            .keybinds
            .active()
            .binds
            .iter()
            .filter(|(a, _)| self.overlay.first_input_timer.enabled || !timer_binds.contains(a))
            .map(|(a, c)| (KeyTarget::Bind(a), c.clone()));
        let swaps = SwapProfileId::ALL.into_iter().filter_map(|id| {
            let target = KeyTarget::Swap(id);
            self.chord(target).map(|c| (target, c.clone()))
        });
        binds.chain(swaps).collect()
    }
}
