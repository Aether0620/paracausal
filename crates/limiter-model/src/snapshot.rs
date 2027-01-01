//! Live state shown by the UI and overlay.
//!
//! Running times are given as start instants, so the app does not need to
//! publish a new snapshot just because time has passed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{BungieState, GameKey, InstanceState, ModuleId, Port, SwapProfileId};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ModuleState {
    /// When the module was turned on. `None` = off.
    pub active_since: Option<Instant>,
    /// When it will turn itself off, if known.
    pub ends_at: Option<Instant>,
    /// Packets waiting to be replayed.
    pub held_packets: u32,
}

impl ModuleState {
    pub fn is_active(&self) -> bool {
        self.active_since.is_some()
    }
}

/// Current speed of one port, in bytes per second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PortRate {
    pub download: f32,
    pub upload: f32,
}

/// Totals of one port since the last reset.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PortStats {
    pub download_bytes: u64,
    pub upload_bytes: u64,
    pub packets: u64,
    pub held: u64,
    pub dropped: u64,
    /// Highest speed in either direction, in bytes per second.
    pub peak: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TimerState {
    /// Set while running.
    pub running_since: Option<Instant>,
    /// Time from before `running_since`.
    pub accumulated: Duration,
    /// Waiting for the first input.
    pub armed: bool,
}

impl TimerState {
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.accumulated
            + self
                .running_since
                .map_or(Duration::ZERO, |t| now.saturating_duration_since(t))
    }
}

/// A swap run in progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwapStatus {
    pub profile: SwapProfileId,
    pub done: u32,
    /// `None` when the run ends on time instead of a count.
    pub total: Option<u32>,
}

/// How the last swap went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapResult {
    /// What ran, such as `Profile 1`.
    pub name: String,
    pub text: String,
    /// It ran to its end, with nothing wrong.
    pub good: bool,
}

/// The search for the loadout slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotSearch {
    pub running: bool,
    /// What it does now, or how it ended.
    pub text: String,
    pub failed: bool,
}

/// A line in the macro status widget.
#[derive(Debug, Clone, PartialEq)]
pub struct MacroStatus {
    pub name: String,
    pub detail: String,
    /// 0 to 1, if known.
    pub progress: Option<f32>,
}

/// What happened to a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogChange {
    On,
    Off,
    /// A one-shot module did its work.
    Used,
    /// One of the app's own windows now exists.
    Opened,
    /// It no longer does.
    Closed,
}

impl LogChange {
    pub fn label(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Used => "used",
            Self::Opened => "opened",
            Self::Closed => "closed",
        }
    }
}

/// What caused a change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum LogCause {
    /// A keybind.
    Key,
    /// The main window.
    Ui,
    /// A macro or swap.
    Macro,
    /// Nobody asked just then: a time limit, a packet, an error or a new
    /// instance.
    #[default]
    Automatic,
    /// For the app's own windows.
    Window(WindowReason),
    /// A file could not be written.
    WriteError,
}

impl LogCause {
    pub fn label(self) -> &'static str {
        match self {
            Self::Key => "keybind",
            Self::Ui => "app window",
            Self::Macro => "macro",
            Self::Automatic => "automatic",
            Self::Window(reason) => reason.label(),
            Self::WriteError => "write error",
        }
    }
}

/// The windows beside the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AppWindow {
    Overlay,
    Crosshair,
    /// The details of a run.
    Run,
}

impl AppWindow {
    pub fn label(self) -> &'static str {
        match self {
            Self::Overlay => "Overlay window",
            Self::Crosshair => "Crosshair window",
            Self::Run => "Run window",
        }
    }
}

/// What one of the app's windows did since the last line of the test log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowNumbers {
    pub name: &'static str,
    pub exists: bool,
    /// As Windows has it. `None` if that is not known.
    pub real: Option<RealWindow>,
    /// In pixels, when it was painted last.
    pub width: u32,
    pub height: u32,
    pub repaints: u32,
    /// Without the time that the graphics driver takes.
    pub longest: Duration,
}

/// What Windows itself says about a window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RealWindow {
    pub visible: bool,
    /// Kept off the screen although it is visible.
    pub cloaked: bool,
    /// It is a layered window that was never told how to show its content, and
    /// Windows shows nothing of such a window.
    pub blank: bool,
    /// Above all normal windows.
    pub topmost: bool,
    pub place: ScreenRect,
}

impl RealWindow {
    /// The user can see it, unless something is over it.
    pub fn is_shown(&self) -> bool {
        let empty = self.place.width == 0 || self.place.height == 0;
        self.visible && !self.cloaked && !self.blank && !empty
    }
}

/// Why one of them was opened or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowReason {
    GameStarted,
    GameClosed,
    TurnedOn,
    TurnedOff,
    Editing,
    EditingDone,
    GamePaused,
    PauseEnded,
    /// The user opened or closed this window itself.
    User,
    /// What it showed is no longer known.
    NothingToShow,
    /// It was not needed before.
    SomethingToShow,
    /// It was replaced although nobody asked for that.
    Recreated,
    /// It went away although it should be there.
    Lost,
}

impl WindowReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::GameStarted => "game started",
            Self::GameClosed => "game closed",
            Self::TurnedOn => "turned on",
            Self::SomethingToShow => "something to show",
            Self::TurnedOff => "turned off",
            Self::Editing => "editing",
            Self::EditingDone => "editing done",
            Self::GamePaused => "game paused",
            Self::PauseEnded => "pause ended",
            Self::User => "app window",
            Self::NothingToShow => "nothing to show",
            Self::Recreated => "recreated",
            Self::Lost => "unexpected",
        }
    }
}

/// One change.
#[derive(Debug, Clone, PartialEq)]
pub struct LogRow {
    /// Local time, already formatted, such as `21:04:17.352`.
    pub time: String,
    /// `None` for modules that are not about one port.
    pub port: Option<Port>,
    /// The module or window.
    pub name: String,
    pub change: LogChange,
    pub cause: LogCause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    Info,
    Success,
    Warning,
}

/// A short message for the overlay. The app removes it after a few seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub text: String,
    pub level: Level,
}

/// A problem shown in the main window until dismissed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppError {
    pub id: u64,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DriverState {
    #[default]
    Stopped,
    Running,
    /// With the reason.
    Failed(String),
}

/// A rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameState {
    pub running: bool,
    /// Destiny is the foreground window.
    pub focused: bool,
    /// A menu is open. Only known while the crosshair needs it.
    pub in_menu: bool,
    /// Where the overlay goes. `None` = the main window's monitor.
    pub window: Option<ScreenRect>,
}

/// What one of Destiny's keys is set to in the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FoundKey {
    /// Platform name of the key.
    Key(String),
    /// Something the app cannot press, with Destiny's name for it.
    Unusable(String),
}

/// What Destiny's settings file says about its keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DestinyKeys {
    /// Without those that are not set.
    pub keys: BTreeMap<GameKey, FoundKey>,
    /// Why nothing is known.
    pub problem: Option<String>,
}

/// A gun that 75 Damage looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Gun {
    Duality,
    Lorentz,
}

impl Gun {
    pub const ALL: [Self; 2] = [Self::Duality, Self::Lorentz];

    pub fn label(self) -> &'static str {
        match self {
            Self::Duality => "Duality",
            Self::Lorentz => "Lorentz Driver",
        }
    }
}

/// Width and height of a [`GunPicture`].
pub const GUN_PICTURE_SIZE: usize = 96;

/// Red, green and blue of every pixel, top row first.
#[derive(Clone, PartialEq, Eq)]
pub struct GunPicture(Arc<[u8]>);

impl GunPicture {
    /// `None` if it is not [`GUN_PICTURE_SIZE`] pixels wide and high.
    pub fn new(rgb: &[u8]) -> Option<Self> {
        let size = GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3;
        (rgb.len() == size).then(|| Self(rgb.into()))
    }

    pub fn rgb(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for GunPicture {
    /// Without the pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GunPicture")
    }
}

/// Bungie's own pictures of these guns, by which 75 Damage recognises them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GunIcons {
    /// Not asked for yet.
    #[default]
    Missing,
    Loading,
    Ready,
    /// Why there are none, for the user.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptInfo {
    pub name: String,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashLog {
    pub name: String,
    pub text: String,
}

/// Everything the UI and overlay display, published by the app.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppSnapshot {
    pub admin: bool,
    pub driver: DriverState,
    /// The user has paused all traffic handling, to compare.
    pub traffic_paused: bool,
    pub game: GameState,
    pub modules: BTreeMap<ModuleId, ModuleState>,
    pub rates: BTreeMap<Port, PortRate>,
    pub stats: BTreeMap<Port, PortStats>,
    pub activity_timer: TimerState,
    pub run_timer: TimerState,
    pub run_best: Option<Duration>,
    pub instance: InstanceState,
    /// Whether there is a usable Bungie API key. The key itself is never in here.
    pub bungie_key: bool,
    /// Whether things are looked up at Bungie: with a key, and switched on.
    pub bungie_on: bool,
    /// Shared, so that a snapshot stays cheap to clone.
    pub bungie: Arc<BungieState>,
    pub first_input_timer: TimerState,
    pub swap: Option<SwapStatus>,
    /// Kept until the next swap has ended.
    pub swap_result: Option<SwapResult>,
    /// `None` until the first search.
    pub slot_search: Option<SlotSearch>,
    pub macros: Vec<MacroStatus>,
    /// Destiny's own keys, as far as macros need them.
    pub destiny_keys: Arc<DestinyKeys>,
    pub gun_icons: GunIcons,
    /// Pictures the user has taken for 75 Damage. Not needed.
    pub guns: BTreeMap<Gun, GunPicture>,
    /// What Spotify plays, while the widget for it is on.
    pub now_playing: crate::NowPlaying,
    /// Oldest first. Shared, so that a snapshot stays cheap to clone.
    pub log: Arc<Vec<Arc<LogRow>>>,
    pub notifications: Vec<Notification>,
    pub errors: Vec<AppError>,
    pub scripts: Vec<ScriptInfo>,
    /// Names of config backups, newest first.
    pub backups: Vec<String>,
    /// Newest first.
    pub crash_logs: Arc<Vec<CrashLog>>,
}

impl AppSnapshot {
    pub fn module(&self, id: ModuleId) -> ModuleState {
        self.modules.get(&id).copied().unwrap_or_default()
    }

    pub fn rate(&self, port: Port) -> PortRate {
        self.rates.get(&port).copied().unwrap_or_default()
    }

    pub fn port_stats(&self, port: Port) -> PortStats {
        self.stats.get(&port).copied().unwrap_or_default()
    }
}
