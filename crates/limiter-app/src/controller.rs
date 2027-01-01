//! The controller: owns all state, and decides what happens. It runs on one
//! thread and waits for messages, hotkeys and the next deadline.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{never, select, Receiver};
use limiter_core::{
    Command, Event as EngineEvent, ModuleOption, ProviderId, Reason, ReconnectProblem, Switch,
};
use limiter_macros::{
    Action, CaptureRequest, CaptureTarget, EndOn, EndReason, Event, GunIcon, ImageArea, Input,
    Macro, MouseButton, Pace, RunState, SampleArea,
};
use limiter_model::{
    AppError, AppEvent, AppSnapshot, AppWindow, BindAction, BungieState, CrashLog, DriverState,
    FileTarget, GameState, Gun, GunIcons, GunPicture, KeyTarget, Level, LogCause, LogChange,
    MacroStatus, ModuleId, ModuleKind, ModuleState, Notification, NowPlaying, PixelTarget, Port,
    ScriptInfo, Secret, Settings, SlotSearch, SwapProfileId, SwapResult, SwapStatus, UiCommand,
    WindowReason,
};
use limiter_net::{NetError, NetEvent, Notice};
use limiter_platform::hotkeys::HotkeyEvent;
use limiter_platform::keys::Key;
use limiter_platform::media::MediaEvent;
use limiter_platform::system::{local_time, PreciseTimers};
use serde_json::Value;

use crate::backend::Shared;
use crate::change_log::ChangeLog;
use crate::configure::{self, Found};
use crate::health;
use crate::instance::InstanceTracker;
use crate::macros::Macros;
use crate::map::{self, Control, MacroId, Work};
use crate::test_log::{Fields, TestLog};
use crate::traffic::Traffic;
use crate::world::{Bests, GunPictures, Message, Outcome, SampleRequest, World};

/// Shortest time between snapshots for the UI.
const PUBLISH_GAP: Duration = Duration::from_millis(100);
/// The engine's own snapshots are at most this old.
const ENGINE_DELAY: Duration = Duration::from_millis(100);
/// How often to check the game: while a macro runs, while the game runs, and
/// while it does not.
const LOOK_BUSY: Duration = Duration::from_millis(100);
const LOOK_IDLE: Duration = Duration::from_millis(250);
const LOOK_CLOSED: Duration = Duration::from_secs(1);
/// Most rows about one window in the log within [`WINDOW_ROWS_TIME`].
const WINDOW_ROWS: u32 = 12;
const WINDOW_ROWS_TIME: Duration = Duration::from_secs(600);
/// How long to wait at the end for the test log, at most. Tests read the file, so
/// they wait for it on a busy PC as well.
const TEST_LOG_TIME: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 1 });
/// How often to check whether a menu is open, for the crosshair. As BobLimt.
const MENU_GAP: Duration = Duration::from_millis(50);
/// How often to check whether the key that started a macro is still down.
const KEY_GAP: Duration = Duration::from_millis(10);
/// How often to check whether scripts have ended.
const SCRIPTS_GAP: Duration = Duration::from_secs(2);
/// How long a notification stays.
const NOTE_TIME: Duration = Duration::from_secs(4);
/// The same for the result of a swap, which is a lot to read.
const RESULT_TIME: Duration = Duration::from_secs(12);
/// The most notifications and errors kept.
const MAX_MESSAGES: usize = 20;

/// They press keys or move the mouse in the game, so only one may run.
const ONE_AT_A_TIME: [(MacroId, &str); 6] = [
    (MacroId::Swap, "a loadout swap"),
    (MacroId::Dialogue, "Dialogue Skip"),
    (MacroId::GroundSkate, "GroundSkate"),
    (MacroId::WishWall, "Wish Wall"),
    (MacroId::Damage75, "75 Damage"),
    (MacroId::SlotFinder, "Test detection"),
];

const NO_ADMIN: &str = "Limiter has no administrator rights, so nothing can be captured. Close \
    it, right-click the program and choose Run as administrator.";

const TRAFFIC_PAUSED: &str =
    "Traffic handling is paused, so nothing can be blocked. Turn that off \
    on the Log page.";

/// How long ports are kept ready for a macro's ticks.
const PREPARE: Duration = Duration::from_secs(10);
/// How often that is renewed for Smooth release while 7500 is on.
const PREPARE_AGAIN: Duration = Duration::from_secs(5);

/// Macros that are of no use without the engine.
const NEED_TRAFFIC: [(MacroId, &str); 4] = [
    (MacroId::Swap, "A loadout swap"),
    (MacroId::Load, "Load Manipulation"),
    (MacroId::Dialogue, "Dialogue Skip"),
    (MacroId::Damage75, "75 Damage"),
];

#[derive(Debug, Clone, Copy, Default)]
struct SwitchState {
    since: Option<Instant>,
    /// The value in the last command.
    sent: bool,
}

/// What is known about the engine of one provider.
#[derive(Debug, Clone, Default)]
struct ProviderState {
    capturing: bool,
    error: Option<String>,
    /// The engine gave up at some point and disabled its modules.
    disabled: bool,
}

#[derive(Debug, Default)]
struct EngineState {
    running: bool,
    number: u64,
    /// Why it could not be started.
    error: Option<String>,
    providers: BTreeMap<ProviderId, ProviderState>,
}

impl EngineState {
    /// Whether commands to this provider can have an effect.
    fn ready(&self, provider: ProviderId) -> bool {
        let state = self.providers.get(&provider);
        self.running && state.is_none_or(|s| s.capturing || s.error.is_none())
    }

    fn state(&self) -> DriverState {
        let mut providers = self.providers.values();
        let failed = providers.find(|s| !s.capturing && s.error.is_some());
        let error = failed
            .and_then(|s| s.error.as_ref())
            .or(self.error.as_ref());
        if let Some(error) = error {
            DriverState::Failed(error.clone())
        } else if self.running && self.providers.values().any(|s| s.capturing) {
            DriverState::Running
        } else {
            DriverState::Stopped
        }
    }
}

/// A macro waits until the keys that started it are up.
#[derive(Debug)]
struct StartKey {
    owner: MacroId,
    /// Platform names.
    keys: Vec<String>,
    look_at: Instant,
}

/// What the controller starts with.
pub struct Start {
    pub settings: Settings,
    pub bests: Bests,
    pub admin: bool,
    /// Problems from before the controller started.
    pub problems: Vec<String>,
}

pub struct Controller {
    world: Box<dyn World>,
    shared: Arc<Shared>,
    settings: Settings,
    admin: bool,

    engine: EngineState,
    /// The user wants to see how the game runs without it. Not saved.
    traffic_paused: bool,
    switches: BTreeMap<Switch, SwitchState>,
    options: BTreeMap<ModuleOption, bool>,

    macros: Macros,
    /// Actions still to be carried out, in order.
    queue: VecDeque<(MacroId, Action)>,
    /// The game stays frozen while this is not empty.
    frozen_by: BTreeSet<MacroId>,
    /// Some macro still has old settings.
    macros_stale: bool,
    /// Since when each module that is not an engine switch has been on.
    since: BTreeMap<ModuleId, Instant>,
    /// What the swap macro is running, or ran last.
    swap_run: Option<SwapProfileId>,
    /// The last start of a swap was not refused.
    swap_ran: bool,
    swap_result: Option<SwapResult>,
    /// Destiny's keys and the pictures of guns.
    found: Found,
    gun_icons: GunIcons,
    start_key: Option<StartKey>,
    /// Presses that were left out, since the user holds the key already.
    left_to_user: BTreeSet<(MacroId, Input)>,
    /// How much of the user's mouse movement the macro that needs it knows,
    /// while it runs.
    mouse_seen: Option<u32>,
    /// When to look for an open menu next.
    menu_at: Option<Instant>,

    game: GameState,
    look_at: Instant,

    traffic: Traffic,
    log: ChangeLog,
    /// Only while the user has turned it on.
    test_log: Option<TestLog>,
    /// For the test log: when to measure next, and the numbers until then.
    health_at: Option<Instant>,
    /// While 7500 is on with Smooth release: when to keep 3074 ready for longer.
    prepare_at: Option<Instant>,
    counts: health::Counts,
    /// When the app started.
    began: Instant,
    /// For the test log: since when each macro runs, and those that have ended
    /// but still have to undo something.
    running_since: BTreeMap<MacroId, Instant>,
    ended: BTreeMap<MacroId, Instant>,
    /// 75 Damage has just moved the mouse to a gun.
    on_gun: bool,
    /// Rows about each window, since when.
    window_rows: BTreeMap<AppWindow, (Instant, u32)>,
    instance: InstanceTracker,
    bungie_key: Option<Secret>,
    bungie: Arc<BungieState>,
    /// What is behind the changes made now.
    cause: LogCause,
    notes: VecDeque<(Notification, Instant)>,
    errors: VecDeque<AppError>,
    next_error: u64,

    key_capture: Option<KeyTarget>,
    pixel_capture: Option<PixelTarget>,
    /// The copy of the screen that a gun picture waits for.
    gun_image: Option<u64>,
    next_image: u64,
    input_events: bool,
    /// The number of the media watcher while there is one.
    media: Option<u64>,
    media_number: u64,
    /// What it reported, without the cover.
    now_playing: NowPlaying,
    cover: Option<Arc<[u8]>>,
    /// Whether the mouse is taken in, and with its movement.
    raw_mouse: Option<bool>,
    /// The window takes no raw input, which would take the mouse from us.
    raw_input_stopped: bool,
    /// A file dialog is open.
    picking: bool,
    scripts: Vec<ScriptInfo>,
    scripts_at: Option<Instant>,
    backups: Vec<String>,
    crash_logs: Arc<Vec<CrashLog>>,

    /// The UI has not seen the latest state.
    dirty: bool,
    published: Option<Instant>,
    /// The engine has news by then.
    refresh_at: Option<Instant>,
}

impl Controller {
    pub fn new(world: Box<dyn World>, shared: Arc<Shared>, start: Start, now: Instant) -> Self {
        let mut controller = Self {
            macros: Macros::new(&start.settings, start.bests),
            world,
            shared,
            settings: start.settings,
            admin: start.admin,
            engine: EngineState::default(),
            traffic_paused: false,
            switches: BTreeMap::new(),
            options: BTreeMap::new(),
            queue: VecDeque::new(),
            frozen_by: BTreeSet::new(),
            macros_stale: false,
            since: BTreeMap::new(),
            swap_run: None,
            swap_ran: false,
            swap_result: None,
            found: Found::default(),
            gun_icons: GunIcons::default(),
            start_key: None,
            left_to_user: BTreeSet::new(),
            mouse_seen: None,
            menu_at: None,
            game: GameState::default(),
            look_at: now,
            traffic: Traffic::default(),
            log: ChangeLog::default(),
            test_log: None,
            health_at: None,
            prepare_at: None,
            counts: health::Counts::default(),
            began: now,
            running_since: BTreeMap::new(),
            ended: BTreeMap::new(),
            on_gun: false,
            window_rows: BTreeMap::new(),
            instance: InstanceTracker::default(),
            bungie_key: None,
            bungie: Arc::default(),
            cause: LogCause::default(),
            notes: VecDeque::new(),
            errors: VecDeque::new(),
            next_error: 0,
            key_capture: None,
            pixel_capture: None,
            gun_image: None,
            next_image: 0,
            input_events: false,
            media: None,
            media_number: 0,
            now_playing: NowPlaying::NotRunning,
            cover: None,
            raw_mouse: None,
            raw_input_stopped: false,
            picking: false,
            scripts: Vec::new(),
            scripts_at: None,
            backups: Vec::new(),
            crash_logs: Arc::default(),
            dirty: true,
            published: None,
            refresh_at: None,
        };
        for problem in start.problems {
            controller.error(problem);
        }
        controller.begin(now);
        controller
    }

    fn begin(&mut self, now: Instant) {
        self.game = self.world.look();
        self.switch_test_log();
        self.broadcast(Event::Focus(self.game.focused), None, now);
        self.found.keys = Arc::new(self.world.destiny_keys());
        for gun in Gun::ALL {
            match self.world.gun_picture(gun) {
                Ok(picture) => self
                    .found
                    .guns
                    .extend(picture.map(|picture| (gun, picture))),
                Err(error) => self.error(error),
            }
        }
        if let Some(icons) = self.world.gun_icons() {
            self.found.icons = icons;
            self.gun_icons = GunIcons::Ready;
        }
        self.configure_macros();
        self.start_engine(now);
        self.world.set_bindings(map::bindings(&self.settings));
        self.load_sound();
        self.list_scripts(now);
        self.list_backups();
        self.crash_logs = Arc::new(self.world.crash_logs());
        match self.world.bungie_key() {
            Ok(None) => {}
            Ok(key) => {
                self.bungie_key = key;
                self.set_account();
                self.tell_bungie(limiter_bungie::Command::Playing(self.game.running));
            }
            Err(error) => self.error(error),
        }
        self.settle(now);
        self.publish(now);
    }

    // ---- Messages ----

    /// Handles a message. False if it was the last one.
    pub fn message(&mut self, message: Message, now: Instant) -> bool {
        match message {
            Message::Quit => return false,
            Message::TestLogFailed => self.test_log_failed(),
            Message::Ui(command) => {
                self.cause = LogCause::Ui;
                self.ui(command, now);
            }
            Message::Net(number, event) => {
                if number == self.engine.number && self.engine.running {
                    self.net(event, now);
                }
            }
            Message::Sample(MacroId::Capture, event) => self.gun_seen(&event, now),
            Message::Sample(owner, event) => self.tell(owner, &event, now),
            Message::Picked(target, result) => self.picked(target, result, now),

            Message::Bungie(state) => {
                // An answer can still arrive after the key was removed.
                if self.bungie_key.is_some() {
                    self.bungie = Arc::new(state);
                    self.dirty = true;
                }
            }
            Message::GunIcons(result) => self.gun_icons_loaded(result),
            Message::Health(numbers) => self.trace_health(numbers),
            Message::Problem(problem) => self.error(problem),
            Message::RawInputStopped => self.raw_input_stopped = true,
            Message::Media(number, event) => self.media_event(number, event),
        }
        self.settle(now);
        self.cause = LogCause::Automatic;
        true
    }

    pub fn hotkey(&mut self, event: HotkeyEvent, now: Instant) {
        match event {
            HotkeyEvent::Fired(id) => {
                if let Some(target) = KeyTarget::from_id(&id) {
                    self.cause = LogCause::Key;
                    self.look(now);
                    self.fire(target, now);
                }
            }
            HotkeyEvent::Captured(chord) => {
                let Some(target) = self.key_capture.take() else {
                    return;
                };
                let chord = map::chord(&chord);
                if matches!(target, KeyTarget::Game(_)) && chord.keys().len() != 1 {
                    self.error("Destiny's own keys must be a single key.".into());
                    self.shared.event(AppEvent::CaptureEnded);
                } else {
                    self.shared.event(AppEvent::KeyCaptured { target, chord });
                }
            }
            HotkeyEvent::CaptureCancelled => {
                if self.key_capture.take().is_some() {
                    self.shared.event(AppEvent::CaptureEnded);
                }
            }
            HotkeyEvent::Input { key, down, cursor } => self.input(key, down, cursor, now),
        }
        self.settle(now);
        self.cause = LogCause::Automatic;
    }

    fn input(&mut self, key: Key, down: bool, (x, y): (i32, i32), now: Instant) {
        let input = map::input(key);
        let cursor = limiter_macros::Point { x, y };
        let event = Event::Input {
            input,
            down,
            cursor,
        };
        self.broadcast(event, None, now);
        // It starts by itself, but not while another macro runs.
        if self.macros.running(MacroId::QuickOpen) && self.input_macro_runs() {
            self.cancel(MacroId::QuickOpen, now);
        }
    }

    /// Why this macro cannot start now, if another of [`ONE_AT_A_TIME`] runs.
    fn refusal(&self, id: MacroId) -> Option<String> {
        let (_, name) = ONE_AT_A_TIME.iter().find(|(one, _)| *one == id)?;
        let mut others = ONE_AT_A_TIME.iter().filter(|(other, _)| *other != id);
        let (_, other) = others.find(|(other, _)| self.macros.running(*other))?;
        let mut text = format!("{name} not started: {other} is running");
        // The names start sentences here.
        if let Some(first) = text.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        Some(text)
    }

    /// Whether one of [`ONE_AT_A_TIME`] is running.
    fn input_macro_runs(&self) -> bool {
        let mut all = ONE_AT_A_TIME.iter();
        all.any(|(id, _)| self.macros.running(*id))
    }

    fn fire(&mut self, target: KeyTarget, now: Instant) {
        match target {
            KeyTarget::Bind(BindAction::Module(module)) => match module.info().kind {
                ModuleKind::OneShot => self.set_module(module, true, now),
                ModuleKind::Toggle if matches!(module, ModuleId::WishWall | ModuleId::Damage75) => {
                    self.start_key_pressed(module, now);
                }
                ModuleKind::Toggle => {
                    let on = !self.is_on(module);
                    self.set_module(module, on, now);
                }
            },
            KeyTarget::Bind(BindAction::ArmTimer) => {
                self.macros.renew_first_input();
                let focus = Event::Focus(self.game.focused);
                self.tell(MacroId::FirstInput, &focus, now);
                self.start(MacroId::FirstInput, now);
            }
            KeyTarget::Bind(BindAction::PauseTimer) => {
                let actions = self.macros.first_input.toggle_pause(now);
                self.act(MacroId::FirstInput, actions);
            }
            KeyTarget::Bind(BindAction::ResetTimer) => {
                self.cancel(MacroId::FirstInput, now);
            }
            KeyTarget::Bind(BindAction::ToggleCrosshair) => {
                self.shared.event(AppEvent::ToggleCrosshair);
            }
            KeyTarget::Swap(id) => {
                if self.macros.running(MacroId::Swap) && self.swap_run == Some(id) {
                    self.cancel(MacroId::Swap, now);
                } else {
                    self.start_swap(id, now);
                }
            }
            // The game's own keys are never registered.
            KeyTarget::Game(_) => {}
        }
    }

    /// The bind of a macro that also stops with it, and that waits until it is
    /// let go.
    fn start_key_pressed(&mut self, module: ModuleId, now: Instant) {
        let Work::Macro(id) = map::work(module) else {
            return;
        };
        let before = self.macros.running(id);
        if !before && !self.may_start(id, now) {
            return;
        }
        let actions = match id {
            MacroId::WishWall => self.macros.wish_wall.hotkey(true, now),
            MacroId::Damage75 => self.macros.damage_75.hotkey(true, now),
            _ => return,
        };
        self.act(id, actions);
        let chord = self
            .settings
            .chord(KeyTarget::Bind(BindAction::Module(module)));
        self.start_key = Some(StartKey {
            owner: id,
            keys: chord.map_or_else(Vec::new, |chord| chord.keys().to_vec()),
            look_at: now + KEY_GAP,
        });
        if !before && self.macros.running(id) {
            self.prepare(id);
            let result = self.world.play_sound();
            self.check(result);
        }
    }

    /// Tells a macro once its start key is up.
    fn look_at_start_key(&mut self, now: Instant) {
        let due = |key: &StartKey| now >= key.look_at;
        if !self.start_key.as_ref().is_some_and(due) {
            return;
        }
        let held = self.world.held_keys();
        let Some(key) = &mut self.start_key else {
            return;
        };
        if key.keys.iter().any(|name| held.contains(name)) {
            key.look_at = now + KEY_GAP;
            return;
        }
        let owner = key.owner;
        self.start_key = None;
        let actions = match owner {
            MacroId::WishWall => self.macros.wish_wall.hotkey(false, now),
            MacroId::Damage75 => self.macros.damage_75.hotkey(false, now),
            _ => return,
        };
        self.act(owner, actions);
    }

    /// Whether the user holds a key or button. Input from macros does not count.
    fn user_holds(&mut self, input: Input) -> bool {
        let held = self.world.held_keys();
        let mut held = held.iter().filter_map(|name| Key::from_name(name));
        held.any(|key| map::input(key) == input)
    }

    /// Checks what a macro itself cannot know, and says why it may not start.
    fn may_start(&mut self, id: MacroId, now: Instant) -> bool {
        if let Some(text) = self.refusal(id) {
            self.note(text, Level::Warning, now);
            return false;
        }
        let needs_traffic = NEED_TRAFFIC.iter().find(|(one, _)| *one == id);
        if let Some((_, name)) = needs_traffic.filter(|_| self.traffic_paused) {
            self.say_paused(&format!("{name} not started"), now);
            return false;
        }
        if ONE_AT_A_TIME.iter().any(|(one, _)| *one == id) {
            // The user wants this now, so what Quick Open still has to press is
            // called off.
            self.cancel(MacroId::QuickOpen, now);
            if id != MacroId::Damage75 {
                // It can hold the inventory key for a moment after its end.
                self.cancel(MacroId::Damage75, now);
            }
            self.run_queue(now);
        }
        let needs_game = match id {
            MacroId::WishWall => Some("Wish Wall"),
            MacroId::SlotFinder => Some("Test detection"),
            _ => None,
        };
        if let Some(name) = needs_game.filter(|_| self.macros.throttle.pauser()) {
            let text = format!("{name} not started: Game Pause is on");
            self.note(text, Level::Warning, now);
            return false;
        }
        let keys = match id {
            MacroId::GroundSkate => configure::ground_skate_keys(&self.settings),
            MacroId::WishWall => configure::wish_wall_keys(&self.settings),
            _ => Vec::new(),
        };
        if !keys.is_empty() {
            self.read_destiny_keys();
            let unusable = configure::unusable_key(&self.settings, &self.found, &keys);
            if let Some((key, name)) = unusable {
                let text = format!(
                    "Destiny has \"{}\" on \"{name}\", which cannot be pressed for you. Set a \
                     key under Modules > Destiny's keys.",
                    key.label()
                );
                self.note("A key is missing, see Limiter".into(), Level::Warning, now);
                self.error(text);
                return false;
            }
        }
        if id == MacroId::Damage75 && !self.has_gun_icons(now) {
            return false;
        }
        if id == MacroId::Damage75 {
            // Its end must not fall into the own hold of 75 Damage, which has to know
            // that 3074 is free again before it starts.
            self.cancel(MacroId::SmoothRelease, now);
            self.run_queue(now);
        }
        if self.macros_stale {
            self.configure_macros();
        }
        true
    }

    /// Whether 75 Damage knows what both guns look like. If Bungie's pictures are
    /// missing, this asks for them.
    fn has_gun_icons(&mut self, now: Instant) -> bool {
        if self.gun_icons == GunIcons::Ready {
            return true;
        }
        self.load_gun_icons();
        // The user's own ones are enough.
        let known = Gun::ALL.iter().all(|gun| self.found.guns.contains_key(gun));
        if !known {
            let text = "75 Damage is getting pictures of its guns. Try again in a moment";
            self.note(text.into(), Level::Warning, now);
        }
        known
    }

    fn load_gun_icons(&mut self) {
        if matches!(self.gun_icons, GunIcons::Missing | GunIcons::Failed(_)) {
            self.gun_icons = GunIcons::Loading;
            self.world.load_gun_icons();
        }
    }

    fn gun_icons_loaded(&mut self, result: Outcome<GunPictures>) {
        self.dirty = true;
        match result {
            Ok(icons) => {
                // They can be used even if they cannot be kept.
                let saved = self.world.save_gun_icons(&icons);
                self.check(saved);
                self.found.icons = icons;
                self.gun_icons = GunIcons::Ready;
                self.configure_macros();
            }
            Err(why) => {
                let text = format!(
                    "The pictures of Duality and Lorentz Driver could not be loaded: {why}. The \
                     next start of 75 Damage tries again. You can also take your own under \
                     Modules > 75 Damage."
                );
                self.gun_icons = GunIcons::Failed(text.clone());
                self.error(text);
            }
        }
    }

    /// The user can change them in the game at any time.
    fn read_destiny_keys(&mut self) {
        let keys = self.world.destiny_keys();
        if *self.found.keys != keys {
            self.found.keys = Arc::new(keys);
            self.configure_macros();
            self.dirty = true;
        }
    }

    fn ui(&mut self, command: UiCommand, now: Instant) {
        match command {
            UiCommand::SetModule { module, on } => {
                self.look(now);
                self.set_module(module, on, now);
            }
            UiCommand::TriggerModule(module) => {
                self.look(now);
                self.set_module(module, true, now);
            }
            UiCommand::SettingsChanged(settings) => self.change_settings(*settings, now),
            UiCommand::StartKeyCapture(target) => {
                self.cancel_captures(now);
                if self.world.capture_keys(true) {
                    self.key_capture = Some(target);
                } else {
                    self.error("Hotkeys are not working, so no key can be set.".into());
                    self.shared.event(AppEvent::CaptureEnded);
                }
            }
            UiCommand::StartPixelCapture(target) => self.start_pixel_capture(target, now),
            UiCommand::CancelCapture => self.cancel_captures(now),
            UiCommand::StopSwap => self.cancel(MacroId::Swap, now),
            UiCommand::FindSlots => {
                self.look(now);
                if !self.macros.running(MacroId::SlotFinder)
                    && self.may_start(MacroId::SlotFinder, now)
                {
                    // Its keys would get into them.
                    if self.key_capture.is_some() || self.pixel_capture.is_some() {
                        self.cancel_captures(now);
                        self.shared.event(AppEvent::CaptureEnded);
                    }
                    self.start(MacroId::SlotFinder, now);
                }
            }
            UiCommand::StopFindSlots => self.cancel(MacroId::SlotFinder, now),
            UiCommand::FinishRun => {
                if self.macros.run.finish(now) {
                    self.save_bests();
                    let actions = self.macros.run.poll(now);
                    self.act(MacroId::Run, actions);
                }
            }
            UiCommand::RestartRun => {
                self.cancel(MacroId::Run, now);
                self.start(MacroId::Run, now);
            }
            UiCommand::ClearPersonalBest => {
                self.macros.clear_bests();
                self.save_bests();
            }
            UiCommand::RunScript(name) => {
                let result = self.world.start_script(&name);
                self.check(result);
                self.list_scripts(now);
            }
            UiCommand::StopScript(name) => {
                let result = self.world.stop_script(&name);
                self.check(result);
                self.list_scripts(now);
            }
            UiCommand::ReloadScripts => self.list_scripts(now),
            UiCommand::OpenScriptsFolder => {
                let result = self.world.open_scripts();
                self.check(result);
            }
            UiCommand::PickFile(target) => {
                if !self.picking {
                    self.picking = true;
                    self.world.pick_file(target);
                }
            }
            UiCommand::ClearLog => self.log.clear(),
            UiCommand::ResetStats => self.traffic.reset_stats(),
            UiCommand::DismissError(id) => self.errors.retain(|error| error.id != id),
            UiCommand::CreateBackup => {
                let result = self.world.create_backup(&self.settings);
                self.check(result);
                self.list_backups();
            }
            UiCommand::RestoreBackup(name) => self.restore_backup(&name),
            UiCommand::OpenBackupsFolder => {
                let result = self.world.open_backups();
                self.check(result);
            }
            UiCommand::LoadGunIcons => {
                // After a failure, only a start tries again.
                if self.gun_icons == GunIcons::Missing {
                    self.load_gun_icons();
                }
            }
            UiCommand::ClearGunPicture(gun) => {
                let result = self.world.save_gun_picture(gun, None);
                if result.is_ok() {
                    self.found.guns.remove(&gun);
                    self.configure_macros();
                }
                self.check(result);
            }
            UiCommand::SetBungieKey(key) => {
                let entered = key.is_some();
                let key = key.and_then(|key| limiter_bungie::parse_key(key.expose()));
                if entered && key.is_none() {
                    return self.error("That does not look like a Bungie API key.".into());
                }
                let result = self.world.save_bungie_key(key.as_ref());
                self.check(result);
                self.bungie_key = key;
                self.bungie = Arc::default();
                self.set_account();
                if self.bungie_key.is_some() {
                    // The worker may just have started.
                    self.tell_bungie(limiter_bungie::Command::Playing(self.game.running));
                    // So that the user sees at once whether it works.
                    self.tell_bungie(limiter_bungie::Command::Refresh);
                }
            }
            UiCommand::RefreshBungie => {
                if self.bungie_key.is_some() {
                    self.tell_bungie(limiter_bungie::Command::Refresh);
                }
            }
            UiCommand::OpenRun(run) => {
                if self.bungie_key.is_some() {
                    self.tell_bungie(limiter_bungie::Command::OpenRun(run));
                }
            }
            UiCommand::OpenPlayer(player) => {
                if self.bungie_key.is_some() {
                    self.tell_bungie(limiter_bungie::Command::OpenPlayer(player));
                }
            }
            UiCommand::OpenTestLogsFolder => {
                let result = self.world.open_test_logs();
                self.check(result);
            }
            UiCommand::PauseTraffic(on) => self.pause_traffic(on, now),
            UiCommand::MainWindowFocus(focused) => {
                self.trace("limiter_window", |_| vec![("focused", focused.into())]);
            }
            UiCommand::WindowShown { name, real } => self.trace("window_shown", |_| {
                let shown = real.is_some_and(|real| real.is_shown());
                vec![
                    ("window", name.into()),
                    ("shown", shown.into()),
                    ("windows_says", health::real_window(real)),
                ]
            }),
            UiCommand::WindowChanged {
                window,
                opened,
                reason,
            } => self.window_changed(window, opened, reason, now),
        }
        self.dirty = true;
    }

    fn tell_bungie(&mut self, command: limiter_bungie::Command) {
        self.world.bungie(command);
    }

    /// Without a key this only stops the lookups.
    fn set_account(&mut self) {
        self.tell_bungie(limiter_bungie::Command::Account {
            key: self.bungie_key.clone(),
            name: self.settings.general.bungie_name.clone(),
        });
    }

    fn restore_backup(&mut self, name: &str) {
        // Never lose the current settings to a restore.
        let result = match self.world.create_backup(&self.settings) {
            Ok(()) => self.world.restore_backup(name),
            Err(error) => Err(error),
        };
        self.list_backups();
        match result {
            // The UI sends them back as changed settings.
            Ok(settings) => {
                let settings = Box::new(settings);
                self.shared.event(AppEvent::SettingsReplaced(settings));
            }
            Err(error) => self.error(error),
        }
    }

    fn picked(&mut self, target: FileTarget, result: Outcome<Option<PathBuf>>, now: Instant) {
        self.picking = false;
        let path = match result {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => return self.error(format!("Could not open the file window: {error}.")),
        };
        match target {
            FileTarget::Script => {
                let result = self.world.add_script(&path);
                self.check(result);
                self.list_scripts(now);
            }
            FileTarget::WindowBackground
            | FileTarget::TickSound
            | FileTarget::BadgeIcon(_)
            | FileTarget::CrosshairImage => match path.into_os_string().into_string() {
                Ok(path) => self.shared.event(AppEvent::FilePicked { target, path }),
                Err(_) => self.error("The name of that file cannot be used.".into()),
            },
        }
    }

    fn change_settings(&mut self, new: Settings, now: Instant) {
        let old = std::mem::replace(&mut self.settings, new);
        self.world.save_settings(&self.settings);
        self.switch_test_log();

        let before = configure::engine(&old);
        for (command, before) in configure::engine(&self.settings).into_iter().zip(before) {
            if command == before {
                continue;
            }
            let provider = command.provider();
            if matches!(command, Command::Set(_, true)) && !self.engine.ready(provider) {
                // The user is trying again. This applies all settings.
                self.make_ready(provider, now);
            } else {
                self.set_up(command, now);
            }
        }

        self.configure_macros();

        let (was, is) = (&old.general, &self.settings.general);
        let sound_changed = was.tick_sound != is.tick_sound || was.volume != is.volume;
        let new_name = was.bungie_name != is.bungie_name;
        // Only these switches count, not whether the overlay shows.
        let (had, has) = (&old.overlay, &self.settings.overlay);
        let first_input_off = had.first_input_timer.enabled && !has.first_input_timer.enabled;
        self.macros.set_run_timer(has.run_timer.enabled);
        if sound_changed {
            self.load_sound();
        }
        if first_input_off {
            self.cancel(MacroId::FirstInput, now);
        }
        if new_name && self.bungie_key.is_some() {
            self.set_account();
            self.tell_bungie(limiter_bungie::Command::Refresh);
        }
        let bindings = map::bindings(&self.settings);
        if bindings != map::bindings(&old) {
            self.world.set_bindings(bindings);
        }
    }

    // ---- Modules ----

    fn is_on(&self, module: ModuleId) -> bool {
        match map::work(module) {
            Work::Switch(switch) => self.switch_since(switch).is_some(),
            Work::Send(_) => false,
            Work::Macro(id) => self.macros.running(id),
            Work::GamePause => self.macros.throttle.pauser(),
        }
    }

    fn switch_since(&self, switch: Switch) -> Option<Instant> {
        self.switches.get(&switch)?.since
    }

    /// Something the user asked for. For a one-shot module, `on` runs it.
    fn set_module(&mut self, module: ModuleId, on: bool, now: Instant) {
        let before = self.is_on(module);
        let work = map::work(module);
        if on && self.traffic_paused && matches!(work, Work::Switch(_) | Work::Send(_)) {
            return self.say_paused(&format!("{} not turned on", module.label()), now);
        }
        match work {
            Work::Switch(switch) => {
                if on {
                    self.make_ready(switch.module().provider(), now);
                }
                if switch == Switch::Api && !on && before {
                    self.untick_7500(now);
                } else {
                    let _ = self.set_switch(switch, on, None, now);
                }
            }
            Work::Send(command) => {
                if on {
                    self.make_ready(command.provider(), now);
                    if self.send(command).is_ok() {
                        let port = module.info().group.port();
                        let cause = self.cause;
                        self.trace("module_used", |_| {
                            vec![
                                ("module", module.label().into()),
                                ("port", port.map(Port::label).into()),
                                ("source", cause.label().into()),
                            ]
                        });
                        self.record(port, module.label(), LogChange::Used, self.cause);
                    }
                }
            }
            Work::Macro(id) => {
                if !on {
                    self.cancel(id, now);
                } else if self.may_start(id, now) {
                    self.start(id, now);
                }
            }
            Work::GamePause => {
                if on {
                    // They would go on without the game.
                    self.cancel(MacroId::WishWall, now);
                    self.cancel(MacroId::SlotFinder, now);
                }
                let actions = self.macros.throttle.set_pauser(on, now);
                self.act(MacroId::Throttle, actions);
            }
        }
        if self.is_on(module) && !before {
            let result = self.world.play_sound();
            self.check(result);
        }
    }

    /// Turns 7500 off for the user. The macro decides how.
    fn untick_7500(&mut self, now: Instant) {
        if self.macros_stale {
            self.configure_macros();
        }
        let aiming = self.user_holds(Input::Mouse(MouseButton::Right));
        let actions = self.macros.smooth_release.untick(aiming, now);
        self.act(MacroId::SmoothRelease, actions);
        self.run_queue(now);
        // Whatever happened, the user wants it off.
        if self.switch_since(Switch::Api).is_some() {
            let _ = self.set_switch(Switch::Api, false, None, now);
        }
    }

    /// Sets a switch in the engine and tells every macro but `by`.
    fn set_switch(
        &mut self,
        switch: Switch,
        on: bool,
        by: Option<MacroId>,
        now: Instant,
    ) -> Outcome {
        let result = self.send(Command::Set(switch, on));
        if result.is_ok() || !on {
            self.switches.entry(switch).or_default().sent = on;
            self.switch_changed(switch, on, by, now);
        }
        self.refresh_at = Some(now + ENGINE_DELAY);
        result
    }

    fn switch_changed(&mut self, switch: Switch, on: bool, by: Option<MacroId>, now: Instant) {
        let state = self.switches.entry(switch).or_default();
        if state.since.is_some() == on {
            return;
        }
        state.since = on.then_some(now);
        if let Some((port, name)) = map::logged(switch) {
            let cause = match by {
                // The user did that, the macro only helped.
                Some(MacroId::SmoothRelease) if switch == Switch::Api => self.cause,
                Some(_) => LogCause::Macro,
                None => self.cause,
            };
            self.record(Some(port), name, change(on), cause);
            self.trace("block", |_| {
                vec![
                    ("block", name.into()),
                    ("port", port.label().into()),
                    ("on", on.into()),
                    ("source", cause.label().into()),
                    ("macro", by.and_then(macro_name).into()),
                ]
            });
        }
        self.dirty = true;
        self.refresh_at = Some(now + ENGINE_DELAY);
        if let Some(module) = map::macro_switch(switch) {
            self.broadcast(Event::Module { module, on }, by, now);
        }
    }

    /// Adds a row to the log, unless the user has turned it off.
    fn record(&mut self, port: Option<Port>, name: &str, change: LogChange, cause: LogCause) {
        if self.settings.general.traffic_log {
            self.log.add(port, name, change, cause);
            self.dirty = true;
        }
    }

    /// A window that comes and goes again and again must not push everything
    /// else out of the log.
    fn window_changed(
        &mut self,
        window: AppWindow,
        opened: bool,
        reason: WindowReason,
        now: Instant,
    ) {
        self.trace("window", |_| {
            vec![
                ("window", window.label().into()),
                ("open", opened.into()),
                ("reason", reason.label().into()),
            ]
        });
        let (since, rows) = self.window_rows.entry(window).or_insert((now, 0));
        if now.saturating_duration_since(*since) >= WINDOW_ROWS_TIME {
            (*since, *rows) = (now, 0);
        }
        *rows += 1;
        let change = if opened {
            LogChange::Opened
        } else {
            LogChange::Closed
        };
        let name = match (*rows).cmp(&WINDOW_ROWS) {
            Ordering::Less => window.label().to_owned(),
            Ordering::Equal => format!("{}, repeating", window.label()),
            Ordering::Greater => return,
        };
        self.record(None, &name, change, LogCause::Window(reason));
    }

    fn set_option(&mut self, option: ModuleOption, on: bool, by: Option<MacroId>, now: Instant) {
        if self.engine.ready(option.module().provider()) {
            let _ = self.send(Command::SetOption(option, on));
        }
        let before = self.options.insert(option, on);
        if before != Some(on) {
            if let Some(module) = map::macro_option(option) {
                self.broadcast(Event::Module { module, on }, by, now);
            }
        }
    }

    // ---- Engine ----

    /// Starts the engine, or starts it again after a failure.
    fn start_engine(&mut self, now: Instant) -> bool {
        self.stop_engine(now);
        self.dirty = true;
        self.engine.number += 1;
        let result = if self.admin {
            self.world.start_engine(self.engine.number)
        } else {
            Err(NO_ADMIN.into())
        };
        if let Err(error) = result {
            self.error(error.clone());
            self.engine.error = Some(error);
            return false;
        }
        self.engine.running = true;
        self.engine.error = None;
        for module in limiter_core::ModuleId::ALL {
            let _ = self.send(Command::Enable(module, true));
        }
        for command in configure::engine(&self.settings) {
            self.set_up(command, now);
        }
        true
    }

    /// Stops the engine as at the end of the app, which sends what is held and
    /// closes every handle, or starts it again. Nothing else changes.
    fn pause_traffic(&mut self, pause: bool, now: Instant) {
        if self.traffic_paused == pause {
            return;
        }
        if pause {
            for (id, _) in NEED_TRAFFIC {
                self.cancel(id, now);
            }
            // It holds 3074 for a moment.
            self.cancel(MacroId::SmoothRelease, now);
            self.run_queue(now);
            self.stop_engine(now);
            // A failure from before does not matter meanwhile.
            self.engine.error = None;
        }
        self.traffic_paused = pause;
        self.trace("traffic", |_| vec![("handled", (!pause).into())]);
        self.record(None, "Traffic handling", change(!pause), self.cause);
        if !pause {
            self.errors.retain(|error| error.message != TRAFFIC_PAUSED);
            self.start_engine(now);
        }
        self.dirty = true;
    }

    /// Says over the game and in the main window why something did not happen.
    fn say_paused(&mut self, what: &str, now: Instant) {
        let text = format!("{what}: traffic handling is paused");
        self.note(text, Level::Warning, now);
        self.error(TRAFFIC_PAUSED.into());
    }

    /// Tries again after a failure, since the user wants something from this
    /// provider. The others go on undisturbed, unless its worker is gone.
    fn make_ready(&mut self, provider: ProviderId, now: Instant) {
        if self.traffic_paused || self.engine.ready(provider) {
            return;
        }
        if !self.engine.running || !self.enable(provider, now) {
            self.start_engine(now);
        }
    }

    /// Enables the modules of a provider whose engine has disabled them, with
    /// the current settings. False if its worker is gone.
    fn enable(&mut self, provider: ProviderId, now: Instant) -> bool {
        let modules = limiter_core::ModuleId::ALL.into_iter();
        for module in modules.filter(|module| module.provider() == provider) {
            if self.world.send(Command::Enable(module, true)).is_err() {
                return false;
            }
        }
        let state = self.engine.providers.entry(provider).or_default();
        state.error = None;
        state.disabled = false;
        self.dirty = true;
        for command in configure::engine(&self.settings) {
            if command.provider() == provider {
                self.set_up(command, now);
            }
        }
        true
    }

    fn stop_engine(&mut self, now: Instant) {
        if self.engine.running {
            self.untick();
            self.engine.running = false;
            self.world.stop_engine();
        }
        self.instance.stop();
        self.engine.providers.clear();
        self.switches_off(None, now);
    }

    /// Turns off every switch that is on, before the engine stops. That sends
    /// what is held. Just stopping would drop some of it.
    fn untick(&mut self) {
        for (switch, state) in &self.switches {
            if state.since.is_some() {
                // Fails if the worker is gone, and then nothing is held.
                let _ = self.world.send(Command::Set(*switch, false));
            }
        }
    }

    /// Marks switches as off, of one provider or of all.
    fn switches_off(&mut self, provider: Option<ProviderId>, now: Instant) {
        let on = self.switches.iter().filter(|(switch, state)| {
            let affected = provider.is_none_or(|p| switch.module().provider() == p);
            affected && state.since.is_some()
        });
        let on: Vec<Switch> = on.map(|(switch, _)| *switch).collect();
        // Even if the user did something else that led to this.
        let cause = std::mem::take(&mut self.cause);
        for switch in on {
            self.switch_changed(switch, false, None, now);
        }
        self.cause = cause;
    }

    /// Carries out a command from [`configure::engine`].
    fn set_up(&mut self, command: Command, now: Instant) {
        match command {
            Command::SetOption(option, on) => self.set_option(option, on, None, now),
            // The engine gets all settings when it starts.
            _ if !self.engine.ready(command.provider()) => {}
            Command::Set(switch, on) => {
                let _ = self.set_switch(switch, on, None, now);
            }
            command => {
                let _ = self.send(command);
            }
        }
    }

    fn send(&mut self, command: Command) -> Outcome {
        let provider = command.provider();
        if self.traffic_paused {
            return Err(TRAFFIC_PAUSED.into());
        }
        if !self.engine.ready(provider) {
            return Err(match self.engine.state() {
                DriverState::Failed(error) => error,
                DriverState::Running | DriverState::Stopped => {
                    "The packet driver is not running.".into()
                }
            });
        }
        let result = self.world.send(command);
        if let Err(error) = &result {
            // The worker is gone, so nothing is captured any more.
            self.provider_failed(provider, error.clone());
            self.engine.providers.entry(provider).or_default().capturing = false;
        }
        result
    }

    fn provider_failed(&mut self, provider: ProviderId, error: String) {
        self.engine.providers.entry(provider).or_default().error = Some(error.clone());
        self.error(error);
        self.dirty = true;
    }

    fn net(&mut self, NetEvent { provider, notice }: NetEvent, now: Instant) {
        match notice {
            Notice::CaptureStarted => {
                let state = self.engine.providers.entry(provider).or_default();
                state.capturing = true;
                state.error = None;
                self.dirty = true;
                if state.disabled {
                    // It works after all, but not for the modules that were
                    // enabled before it did. If the worker has just ended, its
                    // last notice says so.
                    let _ = self.enable(provider, now);
                }
            }
            Notice::CaptureStopped => {
                self.engine.providers.entry(provider).or_default().capturing = false;
                self.dirty = true;
            }
            Notice::Error(error) => {
                self.provider_failed(provider, error.to_string());
                if matches!(error, NetError::WorkerCrashed | NetError::Stopped) {
                    self.switches_off(Some(provider), now);
                }
            }
            Notice::Engine(event) => self.engine_event(provider, event, now),
        }
    }

    fn engine_event(&mut self, provider: ProviderId, event: EngineEvent, now: Instant) {
        match event {
            EngineEvent::Packet {
                remote,
                inbound,
                length,
                outcome,
            } => {
                if provider == ProviderId::Tcp30k {
                    self.dirty |= self.instance.packet(remote, now);
                }
                let size = u32::try_from(length).unwrap_or(u32::MAX);
                if self.test_log.is_some() {
                    self.counts.packet(map::port(provider));
                }
                self.traffic.packet(provider, inbound, size, outcome, now);
                if size > 0 && self.macros.needs_packets() {
                    let event = Event::Packet {
                        port: map::macro_port(provider),
                        direction: map::macro_direction(inbound),
                        size,
                        at: now,
                    };
                    self.broadcast(event, None, now);
                }
            }
            // Also while none runs: a swap has to know the connection before it
            // starts.
            EngineEvent::Upload {
                remote,
                local_port,
                sent,
                acknowledged,
                open,
            } => {
                let event = Event::Upload {
                    remote,
                    local_port,
                    sent,
                    acknowledged,
                    open,
                    at: now,
                };
                self.broadcast(event, None, now);
            }
            EngineEvent::PacketReleased {
                inbound, length, ..
            } => {
                let size = u32::try_from(length).unwrap_or(u32::MAX);
                self.traffic.released(provider, inbound, size, now);
            }
            EngineEvent::Replayed { dropped, .. } => self.traffic.dropped(provider, dropped),
            EngineEvent::HeldDropped { packets } => self.traffic.dropped(provider, packets),
            EngineEvent::SwitchChanged { switch, on, reason } => {
                let sent = self.switches.get(&switch).is_some_and(|s| s.sent);
                // The answer to an older command says nothing about now.
                if reason != Reason::Command || on == sent {
                    self.switch_changed(switch, on, None, now);
                }
                if reason == Reason::ConnectionReset {
                    let text = "7500 turned off: the server reset the connection";
                    self.note(text.into(), Level::Warning, now);
                }
            }
            EngineEvent::CommandIgnored(Command::Set(switch, true)) => {
                self.switch_changed(switch, false, None, now);
            }
            EngineEvent::NewInstance { remote } => {
                self.instance.connected(remote, now);
                // The nearest thing to the start of a load that can be seen.
                // First, so that Dialogue Skip knows if the load is held.
                let skipping = self.macros.running(MacroId::Dialogue);
                let mut refused = None;
                for event in [Event::LoadingStarted, Event::NewInstance] {
                    self.broadcast(event, None, now);
                    // It starts by itself, but not while another macro runs.
                    let refusal = self.refusal(MacroId::Dialogue).filter(|_| !skipping);
                    if let Some(text) = refusal {
                        if self.macros.running(MacroId::Dialogue) {
                            refused = Some(text);
                        }
                        self.cancel(MacroId::Dialogue, now);
                    }
                    self.run_queue(now);
                }
                if let Some(text) = refused {
                    self.note(text, Level::Warning, now);
                }
                self.dirty = true;
            }
            EngineEvent::Reconnected { .. } => {
                if provider == ProviderId::Tcp30k {
                    self.instance.was_reset(now);
                }
                let text = format!("{} connection reset", map::port(provider).label());
                self.note(text, Level::Success, now);
            }
            EngineEvent::ReconnectSkipped { problem, .. } => {
                let why = match problem {
                    ReconnectProblem::Ipv6 => "it uses IPv6",
                    ReconnectProblem::NoRecentData => "it has no recent traffic",
                };
                let port = map::port(provider).label();
                let text = format!("{port} connection not reset: {why}");
                self.note(text, Level::Warning, now);
            }
            // The controller never disables one, so the engine has given up.
            // It also turns off the switches, each with its own event.
            EngineEvent::ModuleEnabled { on: false, .. } => {
                let state = self.engine.providers.entry(provider).or_default();
                state.disabled = true;
            }
            EngineEvent::CommandIgnored(_)
            | EngineEvent::ModuleEnabled { on: true, .. }
            | EngineEvent::InstanceStarted
            | EngineEvent::ResyncStarted { .. }
            | EngineEvent::ResyncFinished { .. }
            | EngineEvent::BreatheStarted { .. }
            | EngineEvent::BreatheFinished { .. }
            | EngineEvent::ReviveFound { .. }
            | EngineEvent::Captured { .. }
            | EngineEvent::Triggered { .. }
            | EngineEvent::AutoJoinStarted { .. }
            | EngineEvent::AutoJoinEnding { .. }
            | EngineEvent::CapacityReached { .. } => {}
        }
    }

    // ---- Macros ----

    fn start(&mut self, id: MacroId, now: Instant) {
        if self.macros_stale {
            self.configure_macros();
        }
        let before = self.macros.running(id);
        let actions = self.macros.get_mut(id).start(now);
        self.act(id, actions);
        if !before && self.macros.running(id) {
            self.prepare(id);
        }
    }

    /// Has the engine divert the ports of a macro, so that a tick in the middle of
    /// it does not have to wait for that.
    fn prepare(&mut self, id: MacroId) {
        for provider in self.macros.ticks(id) {
            self.world.prepare(provider, PREPARE);
        }
    }

    /// Smooth release ticks 3074 just before it unticks 7500, whenever the user does
    /// that. Renewed in short steps, since it cannot be taken back: 3074 is to go
    /// back to watching soon after 7500 is off.
    fn prepare_smooth_release(&mut self, now: Instant) {
        let wanted =
            self.settings.modules.p7500.smooth_release && self.switch_since(Switch::Api).is_some();
        if !wanted {
            self.prepare_at = None;
        } else if self.prepare_at.is_none_or(|at| now >= at) {
            self.prepare_at = Some(now + PREPARE_AGAIN);
            self.world.prepare(ProviderId::Xbox3074, PREPARE);
        }
    }

    /// Stops a macro and undoes what it did.
    fn cancel(&mut self, id: MacroId, now: Instant) {
        // Nothing new may happen. Module changes stay, since some of them put
        // back what the macro has already forgotten about.
        self.queue.retain(|(owner, action)| {
            let acts = matches!(
                action,
                Action::Press(_)
                    | Action::PressIfUp(_)
                    | Action::Click(_)
                    | Action::MoveMouse(_)
                    | Action::MoveMouseBy { .. }
                    | Action::RequestSample { .. }
                    | Action::RequestImage { .. }
                    | Action::SearchImage { .. }
                    | Action::SearchSlots { .. }
                    | Action::FocusGame
                    | Action::SuspendGame
            );
            *owner != id || !acts
        });
        let actions = self.macros.get_mut(id).cancel(now);
        self.act(id, actions);
    }

    fn act(&mut self, id: MacroId, actions: Vec<Action>) {
        self.follow(id);
        self.dirty |= !actions.is_empty();
        self.queue
            .extend(actions.into_iter().map(|action| (id, action)));
    }

    /// Sends an event to one macro.
    fn tell(&mut self, id: MacroId, event: &Event, now: Instant) {
        let actions = self.macros.get_mut(id).on_event(event, now);
        self.act(id, actions);
    }

    fn broadcast(&mut self, event: Event, except: Option<MacroId>, now: Instant) {
        for id in MacroId::ALL {
            if Some(id) != except {
                self.tell(id, &event, now);
            }
        }
    }

    fn start_swap(&mut self, id: SwapProfileId, now: Instant) {
        if self.macros.running(MacroId::Swap) {
            let text = "Loadout swap not started: another one is running";
            self.note(text.into(), Level::Warning, now);
            return;
        }
        if !self.may_start(MacroId::Swap, now) {
            return;
        }
        let profile = configure::swap(&self.settings, id);
        if profile.ports.up_3074 {
            // Its end would let go of the upload that the swap is to hold.
            self.cancel(MacroId::SmoothRelease, now);
            self.run_queue(now);
        }
        self.swap_run = Some(id);
        self.macros.swap.set_profile(profile);
        self.start(MacroId::Swap, now);
        self.swap_ran = self.macros.running(MacroId::Swap);
    }

    fn start_pixel_capture(&mut self, target: PixelTarget, now: Instant) {
        self.cancel_captures(now);
        // The user has just chosen another way.
        self.cancel(MacroId::SlotFinder, now);
        let request = match target {
            PixelTarget::Slot { slot, .. } => {
                CaptureRequest::One(CaptureTarget::Slot(slot.saturating_add(1)))
            }
            PixelTarget::AllSlots { .. } => CaptureRequest::AllSlots,
            // For a gun, only the key press counts.
            PixelTarget::WatchPoint { .. } | PixelTarget::GunPicture(_) => {
                CaptureRequest::One(CaptureTarget::WatchPoint)
            }
        };
        self.macros.renew_capture(request);
        self.tell(MacroId::Capture, &Event::Focus(self.game.focused), now);
        self.pixel_capture = Some(target);
        self.start(MacroId::Capture, now);
    }

    fn cancel_captures(&mut self, now: Instant) {
        if self.key_capture.take().is_some() {
            self.world.capture_keys(false);
        }
        self.pixel_capture = None;
        self.gun_image = None;
        self.cancel(MacroId::Capture, now);
    }

    /// Hands found slots to the UI, which saves them. If a swap or a test finds
    /// none, the old ones stay.
    fn report_slots(&mut self) {
        let found = self.macros.take_found_slots();
        if let Some(found) = found.and_then(configure::save_slots) {
            self.shared.event(AppEvent::SlotsFound(found));
        }
    }

    /// Hands captured points to the UI.
    fn report_captured(&mut self, now: Instant) {
        let Some(target) = self.pixel_capture else {
            return;
        };
        let profile = match target {
            PixelTarget::Slot { profile, .. }
            | PixelTarget::AllSlots { profile }
            | PixelTarget::WatchPoint { profile } => profile,
            PixelTarget::GunPicture(_) => return self.take_gun_picture(target, now),
        };
        for (captured, point) in self.macros.capture.take_captured() {
            let window = self.game.window;
            let color = window.and_then(|window| self.world.pixel(window, point));
            let target = match captured {
                CaptureTarget::Slot(slot) => PixelTarget::Slot {
                    profile,
                    slot: slot.saturating_sub(1),
                },
                CaptureTarget::WatchPoint => PixelTarget::WatchPoint { profile },
            };
            let point = map::pixel_point(point, color);
            self.shared.event(AppEvent::PixelCaptured { target, point });
        }
        if !self.macros.running(MacroId::Capture) {
            self.pixel_capture = None;
            self.shared.event(AppEvent::CaptureEnded);
        }
    }

    /// Copies the gun from the screen once the user has pressed the key.
    fn take_gun_picture(&mut self, target: PixelTarget, now: Instant) {
        if let Some((_, point)) = self.macros.capture.take_captured().pop() {
            let window = self.game.window;
            let place =
                window.and_then(|w| Some((w, ImageArea::EnergyIcon.area(map::macro_area(w))?)));
            let Some((window, area)) = place else {
                self.error("The gun was not captured: Destiny has no window.".into());
                return self.end_gun_picture();
            };
            let mouse = limiter_macros::Area {
                x: point.x,
                y: point.y,
                width: 1,
                height: 1,
            };
            if area.overlaps(mouse) {
                let text = "Move the mouse off the gun, then press F2 again";
                self.note(text.into(), Level::Warning, now);
                self.start_pixel_capture(target, now);
                // Without its hint, which would cover this one.
                self.queue.retain(|(id, _)| *id != MacroId::Capture);
                return;
            }
            self.next_image += 1;
            self.gun_image = Some(self.next_image);
            let (owner, id) = (MacroId::Capture, self.next_image);
            self.world.image(owner, id, ImageArea::EnergyIcon, window);
        }
        if !self.macros.running(MacroId::Capture) && self.gun_image.is_none() {
            self.end_gun_picture();
        }
    }

    fn end_gun_picture(&mut self) {
        self.pixel_capture = None;
        self.gun_image = None;
        self.shared.event(AppEvent::CaptureEnded);
    }

    /// The copy that [`Self::take_gun_picture`] asked for.
    fn gun_seen(&mut self, event: &Event, now: Instant) {
        let (id, image) = match event {
            Event::Image { id, image } => (*id, Some(image)),
            Event::ImageFailed { id } => (*id, None),
            _ => return,
        };
        let Some(PixelTarget::GunPicture(gun)) = self.pixel_capture else {
            return;
        };
        if self.gun_image != Some(id) {
            return;
        }
        let picture = image.ok_or_else(|| "The screen could not be read.".to_owned());
        let picture = picture.and_then(|image| {
            let side = |side: i32| usize::try_from(side).unwrap_or(0);
            let (width, height) = (side(image.area().width), side(image.area().height));
            let icon = GunIcon::new(width, height, image.rgb());
            let icon = icon.map_err(|error| error.to_string())?;
            GunPicture::new(icon.rgb()).ok_or_else(|| "The gun picture is damaged.".into())
        });
        let saved = picture.and_then(|picture| {
            self.world.save_gun_picture(gun, Some(&picture))?;
            self.found.guns.insert(gun, picture);
            Ok(())
        });
        match saved {
            Ok(()) => {
                self.configure_macros();
                let text = format!("Picture of {} saved", gun.label());
                self.note(text, Level::Success, now);
            }
            Err(error) => {
                self.note("The gun was not captured".into(), Level::Warning, now);
                self.error(error);
            }
        }
        self.dirty = true;
        self.end_gun_picture();
    }

    fn configure_macros(&mut self) {
        self.macros_stale = !self.macros.configure(&self.settings, &self.found);
    }

    /// Carries out everything the macros asked for, including what they ask for
    /// in return.
    fn run_queue(&mut self, now: Instant) {
        while let Some((id, action)) = self.queue.pop_front() {
            self.perform(id, action, now);
        }
        // Those that say nothing at their end.
        while let Some((id, _)) = self.ended.first_key_value() {
            self.trace_result(*id, "", now);
        }
    }

    fn perform(&mut self, id: MacroId, action: Action, now: Instant) {
        let result = match action {
            Action::Press(input) if self.may_act(now) => self.press(id, input),
            Action::PressIfUp(input) if self.may_act(now) => {
                if self.user_holds(input) {
                    self.left_to_user.insert((id, input));
                    Ok(())
                } else {
                    self.press(id, input)
                }
            }
            Action::MoveMouseBy { dx, dy } if self.may_act(now) => self.world.move_mouse_by(dx, dy),
            Action::Click(button) if self.may_act(now) => {
                self.world.click(limiter_macros::Input::Mouse(button))
            }
            Action::MoveMouse(point) if self.may_act(now) => {
                self.on_gun = id == MacroId::Damage75;
                self.world.move_mouse(point)
            }
            Action::Press(_)
            | Action::PressIfUp(_)
            | Action::Click(_)
            | Action::MoveMouse(_)
            | Action::MoveMouseBy { .. } => Ok(()),
            Action::Release(input) => {
                if self.left_to_user.remove(&(id, input)) {
                    return;
                }
                let result = self.world.release(input);
                self.trace_input(id, input, false, &result);
                return self.check(result);
            }
            Action::RequestSample { id: sample, area } => {
                self.sample(id, sample, area);
                Ok(())
            }
            Action::RequestImage { id: image, area } => {
                match self.game.window {
                    Some(window) => self.world.image(id, image, area, window),
                    None => self.tell(id, &Event::ImageFailed { id: image }, now),
                }
                Ok(())
            }
            Action::SearchImage { id: image, search } => {
                self.world.search(id, image, search);
                Ok(())
            }
            Action::SearchSlots { id: image, search } => {
                self.world.search_slots(id, image, search);
                Ok(())
            }
            Action::FocusGame => {
                let result = self.world.focus_game();
                self.look(now);
                // The macro waits for the user to do it instead.
                if let Err(error) = result {
                    self.note(error, Level::Warning, now);
                }
                Ok(())
            }
            Action::SetModule { module, on } => match map::control(module) {
                Some(Control::Switch(switch)) => {
                    let result = self.set_switch(switch, on, Some(id), now);
                    if on && id == MacroId::Damage75 && switch == Switch::Api {
                        // Once in every round, which can go on for minutes.
                        self.prepare(id);
                    }
                    // Turning it off without an engine is no problem.
                    if on {
                        result
                    } else {
                        Ok(())
                    }
                }
                Some(Control::Option(option)) => {
                    self.set_option(option, on, Some(id), now);
                    Ok(())
                }
                None => Err("This macro needs something the packet engine cannot do.".into()),
            },
            Action::SuspendGame => self.freeze(id),
            Action::ResumeGame => {
                let result = self.thaw(id);
                return self.check(result);
            }
            Action::Status(text) => {
                self.status(id, text, now);
                Ok(())
            }
        };
        if let Err(error) = result {
            self.error(error);
            self.cancel(id, now);
        }
    }

    /// Whether input would reach the game. If not, stops what depends on it.
    fn may_act(&mut self, now: Instant) -> bool {
        let focused = self.world.is_focused();
        if !focused {
            self.set_focus(false, now);
        }
        focused
    }

    fn sample(&mut self, owner: MacroId, id: u64, area: SampleArea) {
        if let Some(window) = self.game.window {
            self.world.sample(SampleRequest {
                owner,
                id,
                area,
                window,
            });
        }
    }

    fn freeze(&mut self, id: MacroId) -> Outcome {
        if self.frozen_by.is_empty() {
            self.world.freeze()?;
        }
        self.frozen_by.insert(id);
        Ok(())
    }

    fn thaw(&mut self, id: MacroId) -> Outcome {
        if self.frozen_by.remove(&id) && self.frozen_by.is_empty() {
            return self.world.resume();
        }
        Ok(())
    }

    /// Keeps the result of a swap, also one that Dialogue Skip did. False if
    /// this was not the end of one.
    fn keep_swap_result(&mut self, id: MacroId, text: &str, now: Instant) -> bool {
        let RunState::Ended(reason) = self.macros.get(id).status().state else {
            return false;
        };
        let (name, mut text) = match id {
            MacroId::Swap if self.swap_ran => {
                let Some(id) = self.swap_run else {
                    return false;
                };
                (format!("Profile {}", id.label()), text.to_owned())
            }
            MacroId::Dialogue => match text.strip_prefix("Dialogue Skip: ") {
                Some(text) => ("Skip profile".to_owned(), text.to_owned()),
                None => return false,
            },
            _ => return false,
        };
        // Its own text has the numbers only if it got to its end.
        let progress = self.macros.swap.progress(now);
        let stopped = matches!(reason, EndReason::Cancelled | EndReason::FocusLost);
        if id == MacroId::Swap && stopped && progress.clicks > 0 {
            text += &format!(" {} clicks", progress.clicks);
            if progress.paced || progress.sent > 0 {
                let (sent, confirmed) = (progress.sent, progress.acknowledged);
                text += &format!(", {sent} sent, {confirmed} confirmed");
            }
            if progress.paced {
                text += &format!(", {} missed", progress.missed);
            }
            text.push('.');
        }
        self.swap_result = Some(SwapResult {
            name,
            text,
            good: reason == EndReason::Completed,
        });
        true
    }

    fn status(&mut self, id: MacroId, mut text: String, now: Instant) {
        let status = self.macros.get(id).status();
        if matches!(status.state, RunState::Ended(_)) && status.text != text {
            // Progress from just before the end. The result comes next.
            return;
        }
        if matches!(status.state, RunState::Ended(_)) {
            self.trace_result(id, &text, now);
        }
        let time = if self.keep_swap_result(id, &text, now) {
            RESULT_TIME
        } else {
            NOTE_TIME
        };
        if let (MacroId::Capture, Some(PixelTarget::GunPicture(gun))) = (id, self.pixel_capture) {
            match self.macros.get(id).status().state {
                RunState::Running => {
                    let gun = gun.label();
                    text = format!("Equip {gun}, open the inventory, mouse off the gun, F2");
                }
                // The picture itself comes a moment later.
                RunState::Ended(EndReason::Completed) => return,
                RunState::Ended(_) | RunState::Idle => {}
            }
        }
        match self.macros.get(id).status().state {
            RunState::Ended(EndReason::NotConfigured) => {
                self.note(text.clone(), Level::Warning, now);
                self.error(text);
            }
            RunState::Ended(EndReason::TimedOut) if id == MacroId::Damage75 => {
                // It says which step failed. The user may only look later.
                self.note_for(RESULT_TIME, text.clone(), Level::Warning, now);
                self.error(text);
            }
            RunState::Ended(EndReason::TimedOut | EndReason::FocusLost) => {
                self.note_for(time, text, Level::Warning, now);
            }
            RunState::Ended(EndReason::Completed)
                if !matches!(
                    id,
                    MacroId::Throttle | MacroId::SmoothRelease | MacroId::GroundSkate
                ) =>
            {
                self.note_for(time, text, Level::Info, now);
            }
            // Tells the user what to do next.
            RunState::Running if id == MacroId::Capture => self.note(text, Level::Info, now),
            RunState::Ended(EndReason::Completed | EndReason::Cancelled)
            | RunState::Running
            | RunState::Idle => {}
        }
    }

    // ---- Game ----

    fn look(&mut self, now: Instant) {
        let mut game = self.world.look();
        game.in_menu = self.game.in_menu;
        let busy = self.macros.needs_precision() || self.macros.running(MacroId::Load);
        self.look_at = now
            + match game.running {
                true if busy => LOOK_BUSY,
                true => LOOK_IDLE,
                false => LOOK_CLOSED,
            };
        if game == self.game {
            return;
        }
        let before = std::mem::replace(&mut self.game, game);
        let size = |game: GameState| game.window.map(|w| (w.width, w.height));
        if before.running != game.running || size(before) != size(game) {
            self.trace("game", |_| {
                vec![("running", game.running.into()), ("window", window(game))]
            });
        }
        self.dirty = true;
        if before.focused != game.focused {
            self.broadcast(Event::Focus(game.focused), None, now);
        }
        if game.focused && !before.focused {
            self.read_destiny_keys();
        }
        if before.running != game.running && self.bungie_key.is_some() {
            self.tell_bungie(limiter_bungie::Command::Playing(game.running));
        }
        if before.running && !game.running {
            self.instance.stop();
            // Nothing is left to freeze or to time.
            self.cancel(MacroId::Throttle, now);
            self.cancel(MacroId::Activity, now);
        }
    }

    fn set_focus(&mut self, focused: bool, now: Instant) {
        if self.game.focused != focused {
            self.game.focused = focused;
            self.dirty = true;
            self.broadcast(Event::Focus(focused), None, now);
        }
    }

    /// Looks whether a menu is open, while the crosshair hides in menus. The
    /// overlay hears of a change at once.
    fn look_for_menu(&mut self, now: Instant) {
        let crosshair = &self.settings.crosshair;
        let wanted = crosshair.enabled && crosshair.hide_in_menus && self.game.focused;
        let in_menu = if wanted {
            if self.menu_at.is_some_and(|at| now < at) {
                return;
            }
            self.menu_at = Some(now + MENU_GAP);
            self.world.cursor_showing()
        } else {
            self.menu_at = None;
            false
        };
        if self.game.in_menu != in_menu {
            self.game.in_menu = in_menu;
            self.publish(now);
        }
    }

    /// Tells the macro that needs it how far the user has moved the mouse. Of
    /// those, only one runs at a time.
    fn look_at_mouse(&mut self, now: Instant) {
        let running = self.macros.needs_mouse();
        if running != self.mouse_seen.is_some() {
            self.world.watch_mouse(running);
            self.mouse_seen = running.then_some(0);
        }
        let Some(seen) = self.mouse_seen else {
            return;
        };
        let travel = self.world.mouse_travel();
        let moved = i32::try_from(travel.saturating_sub(seen)).unwrap_or(i32::MAX);
        if moved > 0 {
            self.mouse_seen = Some(travel);
            let event = Event::MouseMoved { dx: moved, dy: 0 };
            self.tell(MacroId::WishWall, &event, now);
        }
    }

    // ---- Small things ----

    fn load_sound(&mut self) {
        let general = &self.settings.general;
        let result = self
            .world
            .load_sound(general.tick_sound.as_deref(), general.volume);
        self.check(result);
    }

    fn list_scripts(&mut self, now: Instant) {
        match self.world.scripts() {
            Ok(scripts) => {
                self.dirty |= scripts != self.scripts;
                self.scripts = scripts;
            }
            Err(error) => self.error(error),
        }
        // Without a running script, nothing changes by itself.
        let running = self.scripts.iter().any(|script| script.running);
        self.scripts_at = running.then(|| now + SCRIPTS_GAP);
    }

    fn list_backups(&mut self) {
        match self.world.backups() {
            Ok(backups) => self.backups = backups,
            Err(error) => self.error(error),
        }
        self.dirty = true;
    }

    fn save_bests(&mut self) {
        let result = self.world.save_bests(self.macros.run.bests());
        self.check(result);
    }

    fn check(&mut self, result: Outcome) {
        if let Err(error) = result {
            self.error(error);
        }
    }

    /// Shows a problem in the main window, unless it is there already.
    fn error(&mut self, message: String) {
        if self.errors.iter().any(|error| error.message == message) {
            return;
        }
        if self.errors.len() >= MAX_MESSAGES {
            self.errors.pop_front();
        }
        self.next_error += 1;
        self.errors.push_back(AppError {
            id: self.next_error,
            message,
        });
        self.dirty = true;
    }

    fn note(&mut self, text: String, level: Level, now: Instant) {
        self.note_for(NOTE_TIME, text, level, now);
    }

    fn note_for(&mut self, time: Duration, text: String, level: Level, now: Instant) {
        if self.notes.len() >= MAX_MESSAGES {
            self.notes.pop_front();
        }
        self.notes
            .push_back((Notification { text, level }, now + time));
        self.dirty = true;
    }

    // ---- Test log ----

    /// Turns it on or off, as the settings say.
    fn switch_test_log(&mut self) {
        let wanted = self.settings.general.test_log;
        if wanted == self.test_log.is_some() {
            return;
        }
        self.running_since.clear();
        self.ended.clear();
        self.test_log = None;
        self.health_at = None;
        if !wanted {
            return;
        }
        let Ok(log) = self.world.start_test_log() else {
            return self.test_log_failed();
        };
        self.test_log = Some(log);
        let now = self.world.now();
        // The first line is there to compare with.
        self.health_at = Some(now);
        self.counts = health::Counts::default();
        self.shared.window_numbers();
        for id in MacroId::ALL {
            if macro_name(id).is_some() && self.macros.running(id) {
                self.running_since.insert(id, now);
            }
        }
        self.trace("log_started", |c| {
            vec![
                ("version", env!("CARGO_PKG_VERSION").into()),
                ("date", local_time().date_and_time().into()),
                ("game_running", c.game.running.into()),
                ("game_window", window(c.game)),
                ("settings", configure::for_test_log(&c.settings)),
            ]
        });
    }

    /// Nothing else depends on it, so everything goes on.
    fn test_log_failed(&mut self) {
        if !self.settings.general.test_log {
            return;
        }
        self.test_log = None;
        self.health_at = None;
        self.settings.general.test_log = false;
        // The UI has the settings, and sends them back.
        self.shared.event(AppEvent::TestLogFailed);
        let (off, cause) = (LogChange::Off, LogCause::WriteError);
        self.log.add(None, "Test log", off, cause);
        self.dirty = true;
    }

    /// Adds a line about what was just done. The fields are only made if the log
    /// is on.
    fn trace(&mut self, event: &'static str, fields: impl FnOnce(&Self) -> Fields) {
        if self.test_log.is_none() {
            return;
        }
        let at = self.world.now().saturating_duration_since(self.began);
        let fields = fields(self);
        if let Some(log) = &mut self.test_log {
            log.add(at, event, fields);
        }
    }

    /// For the controller's own numbers in the test log. `waiting` are messages.
    pub fn handled(&mut self, waiting: usize, time: Duration) {
        if self.test_log.is_some() {
            self.counts.handled(waiting, time);
        }
    }

    fn trace_health(&mut self, numbers: limiter_platform::health::Health) {
        if self.test_log.is_none() {
            return;
        }
        let counts = std::mem::take(&mut self.counts);
        let windows = self.shared.window_numbers();
        self.trace("health", |c| {
            let on = health::On {
                overlay: c.settings.overlay.visible,
                crosshair: c.settings.crosshair.enabled,
                traffic: !c.traffic_paused,
            };
            health::line(numbers, &windows, &counts, &on, c.world.engine_health())
        });
    }

    /// Presses a key or button for a macro.
    fn press(&mut self, id: MacroId, input: Input) -> Outcome {
        let result = self.world.press(input);
        self.trace_input(id, input, true, &result);
        result
    }

    /// Only for the macros whose steps are wanted. Never for what the user
    /// presses.
    fn trace_input(&mut self, id: MacroId, input: Input, down: bool, result: &Outcome) {
        let step = match (id, input) {
            (MacroId::GroundSkate, _) => None,
            (MacroId::Damage75, Input::Key(_)) => Some("inventory"),
            (MacroId::Damage75, Input::Mouse(MouseButton::Right)) => Some("aim"),
            (MacroId::Damage75, _) if self.on_gun => Some("click"),
            (MacroId::Damage75, _) => Some("shot"),
            _ => return,
        };
        if !down || step != Some("click") {
            self.on_gun = false;
        }
        let error = result.as_ref().err().cloned();
        self.trace("input", |_| {
            let mut fields = vec![
                ("macro", macro_name(id).into()),
                ("key", map::key(input).name().into()),
                ("down", down.into()),
            ];
            fields.extend(step.map(|step| ("step", step.into())));
            fields.extend(error.map(|error| ("error", error.into())));
            fields
        });
    }

    /// Notices that a macro has started or ended. Call after anything that may
    /// do that.
    fn follow(&mut self, id: MacroId) {
        if self.test_log.is_none() || macro_name(id).is_none() {
            return;
        }
        let running = self.macros.running(id);
        if running == self.running_since.contains_key(&id) {
            return;
        }
        if !running {
            // The result comes once everything is undone.
            let since = self.running_since.remove(&id);
            self.ended.extend(since.map(|since| (id, since)));
            return;
        }
        // It started again before that.
        self.ended.remove(&id);
        self.running_since.insert(id, self.world.now());
        self.trace("macro_start", |c| {
            let mut fields = vec![("macro", macro_name(id).into())];
            fields.extend(c.start_details(id));
            fields
        });
    }

    fn start_details(&self, id: MacroId) -> Fields {
        let modules = &self.settings.modules;
        match id {
            MacroId::Swap => {
                let profile = self.swap_run.map(SwapProfileId::label);
                let mut fields = vec![("profile", profile.into())];
                fields.extend(configure::swap_for_test_log(self.macros.swap.profile()));
                fields
            }
            MacroId::Damage75 => vec![("untick_ms", modules.p7500.damage_75_untick_ms.into())],
            MacroId::GroundSkate => configure::ground_skate_for_test_log(&self.settings),
            _ => Vec::new(),
        }
    }

    /// Also for one that could not start, which then has no duration.
    fn trace_result(&mut self, id: MacroId, text: &str, now: Instant) {
        let since = self.ended.remove(&id);
        let (Some(name), RunState::Ended(reason)) =
            (macro_name(id), self.macros.get(id).status().state)
        else {
            return;
        };
        let result = match reason {
            EndReason::Completed => "completed",
            EndReason::Cancelled => "cancelled",
            EndReason::TimedOut => "timed out",
            EndReason::FocusLost => "focus lost",
            EndReason::NotConfigured => "not configured",
        };
        self.trace("macro_result", |c| {
            let mut fields = vec![
                ("macro", name.into()),
                ("result", result.into()),
                ("text", text.into()),
            ];
            let Some(since) = since else {
                return fields;
            };
            let time = c.world.now().saturating_duration_since(since);
            fields.push(("duration_ms", millis(time)));
            if id == MacroId::Swap {
                let progress = c.macros.swap.progress(now);
                // As in the text. The ending loadout is sent as well.
                let profile = c.macros.swap.profile();
                let applied = progress.paced && profile.pace == Pace::Applied;
                let counted = match profile.end_on {
                    EndOn::Swaps { .. } => progress.confirmed,
                    EndOn::Sent { .. } if applied => progress.acknowledged,
                    EndOn::Sent { .. } => progress.sent,
                    EndOn::Time { .. } if progress.paced => progress.sent,
                    EndOn::Time { .. } => progress.clicks,
                };
                let counted = counted.min(progress.target.unwrap_or(u32::MAX));
                fields.extend([
                    ("counted", counted.into()),
                    ("seen_at_watch_point", progress.confirmed.into()),
                    ("wanted", progress.target.into()),
                    ("clicking_ms", millis(progress.elapsed)),
                    ("clicks", progress.clicks.into()),
                    ("sent", progress.sent.into()),
                    ("confirmed", progress.acknowledged.into()),
                    ("missed", progress.missed.into()),
                    // In the order of the clicks. The ending loadout has one number.
                    ("bytes_per_click", c.macros.swap.bytes_per_click().into()),
                ]);
            }
            fields
        });
    }

    // ---- Time ----

    /// Does everything that is due.
    pub fn tick(&mut self, now: Instant) {
        if now >= self.look_at {
            self.look(now);
        }
        self.look_at_start_key(now);
        // Before the macro decides whether to step on the plate.
        self.look_at_mouse(now);
        for id in MacroId::ALL {
            let due = self.macros.get(id).next_deadline();
            if due.is_some_and(|due| now >= due) {
                let actions = self.macros.get_mut(id).poll(now);
                self.act(id, actions);
                self.run_queue(now);
            }
        }
        if self.health_at.is_some_and(|at| now >= at) {
            self.health_at = Some(now + health::GAP);
            self.world.measure_health();
        }
        let before = self.notes.len();
        self.notes.retain(|(_, until)| now < *until);
        self.dirty |= self.notes.len() != before;
        self.dirty |= self.traffic.tick(now);
        self.dirty |= self.instance.tick(now);
        if self.scripts_at.is_some_and(|at| now >= at) {
            self.list_scripts(now);
        }
        if self.refresh_at.is_some_and(|at| now >= at) {
            self.refresh_at = None;
            self.dirty = true;
        }
        self.settle(now);
        if self.publish_due().is_some_and(|due| now >= due) {
            self.publish(now);
        }
    }

    /// When [`Self::tick`] next has something to do.
    pub fn deadline(&self) -> Instant {
        [
            self.macros.deadline(),
            self.notes.iter().map(|(_, until)| *until).min(),
            self.traffic.deadline(),
            self.instance.deadline(),
            self.scripts_at,
            self.refresh_at,
            self.menu_at,
            self.health_at,
            self.prepare_at,
            self.start_key.as_ref().map(|key| key.look_at),
            self.publish_due(),
        ]
        .into_iter()
        .flatten()
        .fold(self.look_at, Instant::min)
    }

    pub fn needs_precision(&self) -> bool {
        self.macros.needs_precision()
    }

    /// Finishes up after anything that may have changed the macros.
    fn settle(&mut self, now: Instant) {
        self.prepare_smooth_release(now);
        self.run_queue(now);
        self.report_captured(now);
        self.report_slots();
        self.look_at_mouse(now);
        self.look_for_menu(now);
        for module in ModuleId::ALL.iter().copied() {
            if matches!(map::work(module), Work::Switch(_) | Work::Send(_)) {
                continue;
            }
            let on = self.is_on(module);
            if on == self.since.contains_key(&module) {
                continue;
            }
            if on {
                self.since.insert(module, now);
            } else {
                self.since.remove(&module);
            }
            let port = module.info().group.port();
            self.record(port, module.label(), change(on), self.cause);
        }
        let input_events = self.macros.needs_input();
        if input_events != self.input_events {
            self.input_events = input_events;
            self.world.set_input_events(input_events);
        }
        self.watch_widgets();
    }

    /// Starts and stops what only the overlay widgets need.
    fn watch_widgets(&mut self) {
        let paused = self.is_on(ModuleId::GamePause);
        let (media, mouse) = widgets_wanted(&self.settings, self.game, paused);
        if media != self.media.is_some() {
            self.media_number += 1;
            // Also if it fails, so that it is not tried again and again.
            self.media = media.then_some(self.media_number);
            if let Err(error) = self.world.watch_media(self.media) {
                self.error(error);
            }
            (self.now_playing, self.cover) = (NowPlaying::NotRunning, None);
            self.dirty = true;
        }
        let mouse = mouse.filter(|_| self.raw_input_stopped);
        if mouse != self.raw_mouse {
            self.raw_mouse = mouse;
            if let Err(error) = self.world.watch_raw_mouse(mouse) {
                self.error(error);
            }
        }
    }

    fn media_event(&mut self, number: u64, event: MediaEvent) {
        // One that was dropped may still have something on the way.
        if self.media != Some(number) {
            return;
        }
        match event {
            MediaEvent::State(state) => self.now_playing = map::now_playing(state),
            MediaEvent::Cover(cover) => self.cover = cover.map(|cover| cover.0),
        }
        self.dirty = true;
    }

    // ---- Snapshot ----

    fn publish_due(&self) -> Option<Instant> {
        self.dirty
            .then(|| self.published.map_or(self.look_at, |at| at + PUBLISH_GAP))
    }

    fn publish(&mut self, now: Instant) {
        if self.macros_stale {
            self.configure_macros();
        }
        self.dirty = false;
        self.published = Some(now);
        self.shared.publish(self.snapshot(now));
    }

    fn snapshot(&self, now: Instant) -> AppSnapshot {
        AppSnapshot {
            admin: self.admin,
            driver: self.engine.state(),
            traffic_paused: self.traffic_paused,
            game: self.game,
            modules: self.module_states(),
            rates: self.traffic.rates(),
            stats: self.traffic.stats(),
            activity_timer: self.macros.activity_state(now),
            run_timer: self.macros.run_state(now),
            run_best: self.macros.best(),
            instance: self.instance.state(),
            bungie_key: self.bungie_key.is_some(),
            bungie: self.bungie.clone(),
            first_input_timer: self.macros.first_input_state(now),
            swap: self.swap_status(now),
            swap_result: self.swap_result.clone(),
            slot_search: self.slot_search(),
            macros: self.macro_statuses(),
            destiny_keys: self.found.keys.clone(),
            guns: self.found.guns.clone(),
            gun_icons: self.gun_icons.clone(),
            now_playing: match self.now_playing.clone() {
                NowPlaying::Track(mut track) => {
                    track.cover.clone_from(&self.cover);
                    NowPlaying::Track(track)
                }
                other => other,
            },
            log: self.log.rows(),
            notifications: self.notes.iter().map(|(note, _)| note.clone()).collect(),
            errors: self.errors.iter().cloned().collect(),
            scripts: self.scripts.clone(),
            backups: self.backups.clone(),
            crash_logs: self.crash_logs.clone(),
        }
    }

    fn module_states(&self) -> BTreeMap<ModuleId, ModuleState> {
        let mut engine = BTreeMap::new();
        if self.switches.values().any(|state| state.since.is_some()) {
            for provider in ProviderId::ALL {
                let modules = self.world.engine_state(provider).map(|s| s.modules);
                for module in modules.into_iter().flatten() {
                    engine.insert(module.module, module);
                }
            }
        }
        let state = |module: ModuleId| match map::work(module) {
            Work::Switch(switch) => {
                let active_since = Some(self.switch_since(switch)?);
                let known = engine.get(&switch.module());
                Some(ModuleState {
                    active_since,
                    ends_at: known.and_then(|m| m.ends_at),
                    held_packets: known.map_or(0, |m| u32::try_from(m.held).unwrap_or(u32::MAX)),
                })
            }
            Work::Send(_) => None,
            Work::Macro(_) | Work::GamePause => Some(ModuleState {
                active_since: Some(*self.since.get(&module)?),
                ends_at: (module == ModuleId::LoadManipulation)
                    .then(|| self.macros.load.next_deadline())
                    .flatten(),
                held_packets: 0,
            }),
        };
        let modules = ModuleId::ALL.iter();
        modules.filter_map(|m| Some((*m, state(*m)?))).collect()
    }

    fn swap_status(&self, now: Instant) -> Option<SwapStatus> {
        let profile = self.swap_run?;
        if !self.macros.running(MacroId::Swap) {
            return None;
        }
        let progress = self.macros.swap.progress(now);
        Some(SwapStatus {
            profile,
            // As the macro counts them in its own text.
            done: match self.macros.swap.profile().end_on {
                EndOn::Swaps { .. } => progress.confirmed,
                EndOn::Sent { .. }
                    if progress.paced && self.macros.swap.profile().pace == Pace::Applied =>
                {
                    progress.acknowledged
                }
                EndOn::Sent { .. } => progress.sent,
                EndOn::Time { .. } if progress.paced => progress.sent,
                EndOn::Time { .. } => progress.clicks,
            },
            total: progress.target,
        })
    }

    fn slot_search(&self) -> Option<SlotSearch> {
        let status = self.macros.slot_finder.status();
        let failed = match status.state {
            RunState::Idle => return None,
            RunState::Running | RunState::Ended(EndReason::Completed | EndReason::Cancelled) => {
                false
            }
            RunState::Ended(_) => true,
        };
        let failure = self.macros.slot_finder.failure();
        Some(SlotSearch {
            running: status.state == RunState::Running,
            text: failure.map_or(status.text, str::to_owned),
            failed,
        })
    }

    fn macro_statuses(&self) -> Vec<MacroStatus> {
        let status = |name: String, id: MacroId| {
            let text = self.macros.get(id).status().text;
            // There is only room for a few words.
            let short = text.strip_prefix(name.as_str()).unwrap_or(&text).trim();
            let fits = !short.is_empty() && short.len() <= 14;
            MacroStatus {
                detail: if fits { short } else { "running" }.to_owned(),
                name,
                progress: None,
            }
        };
        let modules = [
            ModuleId::LoadManipulation,
            ModuleId::DialogueSkip,
            ModuleId::GroundSkate,
            ModuleId::WishWall,
            ModuleId::Damage75,
            ModuleId::GamePause,
        ];
        let mut list = Vec::new();
        for module in modules.into_iter().filter(|m| self.is_on(*m)) {
            let name = module.info().badge.to_owned();
            list.push(match map::work(module) {
                Work::Macro(id) => status(name, id),
                Work::Switch(_) | Work::Send(_) | Work::GamePause => MacroStatus {
                    name,
                    detail: "on".into(),
                    progress: None,
                },
            });
        }
        list
    }

    // ---- End ----

    /// Puts everything back. Every step runs, whatever happens in the others.
    pub fn shutdown(&mut self, now: Instant) {
        for id in MacroId::ALL {
            self.attempt(|c| {
                c.cancel(id, now);
                c.run_queue(now);
            });
        }
        self.queue.clear();
        self.frozen_by.clear();
        self.attempt(|c| {
            let _ = c.world.resume();
        });
        self.attempt(|c| {
            let _ = c.world.release_all();
        });
        self.attempt(|c| c.world.stop_scripts());
        self.attempt(|c| {
            if c.engine.running {
                c.untick();
            }
        });
        self.attempt(|c| {
            c.engine.running = false;
            c.world.stop_engine();
        });
        self.attempt(|c| {
            let _ = c.world.watch_media(None);
            let _ = c.world.watch_raw_mouse(None);
        });
        self.attempt(|c| {
            c.world.save_settings(&c.settings);
            c.world.finish_saving();
        });
        self.attempt(|c| {
            if let Some(log) = c.test_log.take() {
                log.finish(TEST_LOG_TIME);
            }
        });
    }

    fn attempt(&mut self, step: impl FnOnce(&mut Self)) {
        // The panic hook has written it down.
        let _ = catch_unwind(AssertUnwindSafe(|| step(self)));
    }
}

/// Whether to watch what Spotify plays, and whether to take in the mouse, with
/// its movement or only the wheel.
fn widgets_wanted(settings: &Settings, game: GameState, paused: bool) -> (bool, Option<bool>) {
    let o = &settings.overlay;
    let overlay = o.visible && (game.running || o.always_visible || paused);
    let layout = o.inputs.layout.data();
    let has_mouse = layout.is_some_and(|layout| layout.mouse.is_some());
    let uses = o.inputs.mouse_pad || o.inputs.wheel;
    let mouse = overlay && o.key_display.enabled && has_mouse && uses;
    (o.now_playing.enabled, mouse.then_some(o.inputs.mouse_pad))
}

/// What the test log calls a macro. `None` for the timers and captures, which
/// only follow what the user does.
fn macro_name(id: MacroId) -> Option<&'static str> {
    Some(match id {
        MacroId::Swap => "Loadout swap",
        MacroId::Load => "Load Manipulation",
        MacroId::SmoothRelease => "Smooth release",
        MacroId::Dialogue => "Dialogue Skip",
        MacroId::GroundSkate => "GroundSkate",
        MacroId::WishWall => "Wish Wall",
        MacroId::Damage75 => "75 Damage",
        MacroId::SlotFinder => "Test detection",
        MacroId::Throttle => "Game Pause",
        MacroId::QuickOpen => "Quick Open",
        MacroId::Capture | MacroId::Activity | MacroId::Run | MacroId::FirstInput => return None,
    })
}

fn window(game: GameState) -> Value {
    let size = game.window.map(|w| vec![w.width, w.height]);
    size.into()
}

fn millis(time: Duration) -> Value {
    (time.as_micros() as f64 / 1000.0).into()
}

fn change(on: bool) -> LogChange {
    if on {
        LogChange::On
    } else {
        LogChange::Off
    }
}

/// Runs the controller until it is told to quit. Always shuts down properly,
/// also after a panic. True if there was none.
pub fn run(
    mut controller: Controller,
    messages: &Receiver<Message>,
    mut hotkeys: Receiver<HotkeyEvent>,
) -> bool {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut precise = None;
        loop {
            if !controller.needs_precision() {
                precise = None;
            } else if precise.is_none() {
                precise = Some(PreciseTimers::start());
            }
            let wait = controller
                .deadline()
                .saturating_duration_since(Instant::now());
            let mut began = Instant::now();
            select! {
                recv(messages) -> message => {
                    // An error means that all other threads are gone.
                    let message = message.unwrap_or(Message::Quit);
                    began = Instant::now();
                    if !controller.message(message, Instant::now()) {
                        return;
                    }
                }
                recv(hotkeys) -> event => match event {
                    Ok(event) => {
                        began = Instant::now();
                        controller.hotkey(event, began);
                    }
                    Err(_) => hotkeys = never(),
                },
                default(wait) => began = Instant::now(),
            }
            controller.tick(Instant::now());
            controller.handled(messages.len(), began.elapsed());
        }
    }));
    controller.shutdown(Instant::now());
    // Without the controller, the window would only pretend to work.
    controller.shared.event(AppEvent::Quit);
    result.is_ok()
}

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
