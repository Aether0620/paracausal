//! The controller with a fake world: no driver, no windows, no input, no files.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use limiter_core::{Config, ModuleSnapshot, PacketOutcome, Snapshot};
use limiter_macros::{
    Area, GunSearch, GunSeen, GunsSeen, Point, Rgb, ScreenImage, SlotSearch, SlotsSeen,
};
use limiter_model::{
    Chord, DestinyKeys, FoundKey, GameKey, InputLayout, LogRow, PixelPoint, ScreenRect,
    GUN_PICTURE_SIZE,
};
use limiter_platform::hotkeys::{Binding, Chord as KeyChord};
use limiter_platform::media::{self, Cover, MediaState};

use super::*;

const WINDOW: ScreenRect = ScreenRect {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};

#[derive(Default)]
struct Fake {
    /// Everything but reads, in order.
    calls: Vec<String>,
    commands: Vec<Command>,
    bindings: Vec<Binding>,
    samples: Vec<SampleRequest>,
    game: GameState,
    held: Vec<Input>,
    frozen: bool,
    /// Calls that return an error, and calls that panic.
    fail: Vec<&'static str>,
    panic: Vec<&'static str>,
    saved: Option<Settings>,
    key: Option<Secret>,
    bungie: Vec<limiter_bungie::Command>,
    /// Held by the user, besides W.
    user_holds: Vec<String>,
    pointer: bool,
    /// How often the pointer was looked at.
    looks: usize,
    travel: u32,
    watching: bool,
    keys: DestinyKeys,
    guns: BTreeMap<Gun, GunPicture>,
    /// Bungie's pictures that were saved.
    icons: Option<Vec<GunPicture>>,
    icon_requests: usize,
    /// What the screen reader has to say, for [`Test::wait`].
    answers: Vec<(MacroId, Event)>,
    inventory: Inventory,
    /// The loadout page opens, but has no slots.
    no_loadouts: bool,
    /// Neither gun is recognised.
    no_guns: bool,
    /// Clicks on Lorentz Driver do nothing.
    no_swap: bool,
    /// What each search for the loadout slots found.
    slots_seen: Vec<String>,
    now: Option<Instant>,
    /// File of the test log.
    test_log: Option<PathBuf>,
    test_log_failed: bool,
    /// How often the numbers for it were wanted.
    measured: usize,
    /// How often the engine was asked for its own.
    engine_asked: usize,
    prepared: Vec<(ProviderId, Duration)>,
}

/// Destiny's inventory with two guns, one in the slot and one beside it.
#[derive(Default)]
struct Inventory {
    open: bool,
    lorentz_equipped: bool,
    mouse_beside: bool,
    /// The last copy was of the slot.
    slot: bool,
    /// Its loadout page.
    page: bool,
}

const SLOT: Area = Area {
    x: 471,
    y: 471,
    width: 96,
    height: 96,
};
const BESIDE: Area = Area {
    x: 364,
    y: 471,
    width: 96,
    height: 96,
};

impl Fake {
    fn call(&mut self, name: &'static str, detail: String) -> Outcome {
        self.calls.push(format!("{name}{detail}"));
        assert!(!self.panic.contains(&name), "{name} panics");
        if self.fail.contains(&name) {
            return Err(format!("{name} failed."));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
struct FakeWorld(Arc<Mutex<Fake>>);

impl FakeWorld {
    fn get(&self) -> MutexGuard<'_, Fake> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl World for FakeWorld {
    fn start_engine(&mut self, _number: u64) -> Outcome {
        self.get().call("start engine", String::new())
    }
    fn send(&mut self, command: Command) -> Outcome {
        self.get().commands.push(command);
        self.get().call("send", format!(" {command:?}"))
    }
    fn prepare(&mut self, provider: ProviderId, time: Duration) {
        self.get().prepared.push((provider, time));
    }
    fn engine_state(&self, provider: ProviderId) -> Option<Snapshot> {
        let mut snapshot = limiter_core::ProviderEngine::new(provider).snapshot();
        snapshot.modules = vec![ModuleSnapshot {
            module: limiter_core::ModuleId::Pve,
            enabled: true,
            active_since: None,
            ends_at: None,
            held: 7,
            switches: Vec::new(),
        }];
        Some(snapshot)
    }
    fn stop_engine(&mut self) {
        let _ = self.get().call("stop engine", String::new());
    }
    fn press(&mut self, input: Input) -> Outcome {
        let mut fake = self.get();
        fake.held.push(input);
        let no_swap = fake.no_swap;
        let inventory = &mut fake.inventory;
        match input {
            Input::Key(0x70) => {
                inventory.open = !inventory.open;
                inventory.page = false;
            }
            Input::Key(0x25) => inventory.page = inventory.open,
            Input::Mouse(MouseButton::Left) if inventory.open && inventory.mouse_beside => {
                inventory.lorentz_equipped = !inventory.lorentz_equipped && !no_swap;
            }
            _ => {}
        }
        fake.call("press", format!(" {input:?}"))
    }
    fn release(&mut self, input: Input) -> Outcome {
        self.get().held.retain(|held| *held != input);
        self.get().call("release", format!(" {input:?}"))
    }
    fn click(&mut self, input: Input) -> Outcome {
        self.get().call("click", format!(" {input:?}"))
    }
    fn move_mouse(&mut self, to: Point) -> Outcome {
        let at = Area {
            x: to.x,
            y: to.y,
            width: 1,
            height: 1,
        };
        self.get().inventory.mouse_beside = BESIDE.overlaps(at);
        self.get().call("move", format!(" {} {}", to.x, to.y))
    }
    fn move_mouse_by(&mut self, dx: i32, dy: i32) -> Outcome {
        self.get().call("turn", format!(" {dx} {dy}"))
    }
    fn release_all(&mut self) -> Outcome {
        self.get().held.clear();
        self.get().call("release all", String::new())
    }
    fn look(&mut self) -> GameState {
        self.get().game
    }
    fn is_focused(&mut self) -> bool {
        self.get().game.focused
    }
    fn focus_game(&mut self) -> Outcome {
        self.get().call("focus", String::new())
    }
    fn freeze(&mut self) -> Outcome {
        self.get().call("freeze", String::new())?;
        self.get().frozen = true;
        Ok(())
    }
    fn resume(&mut self) -> Outcome {
        self.get().call("resume", String::new())?;
        self.get().frozen = false;
        Ok(())
    }
    fn sample(&mut self, request: SampleRequest) {
        let mut fake = self.get();
        fake.samples.push(request);
        if request.area == SampleArea::Inventory {
            let white = if fake.inventory.open { 5 } else { 4 };
            let seen = Event::BorderSample {
                id: request.id,
                white,
            };
            fake.answers.push((request.owner, seen));
        }
    }
    fn pixel(&mut self, _window: ScreenRect, _point: Point) -> Option<Rgb> {
        Some(Rgb { r: 1, g: 2, b: 3 })
    }
    fn image(&mut self, owner: MacroId, id: u64, area: ImageArea, window: ScreenRect) {
        let game = map::macro_area(window);
        let area_ = area.area(game).unwrap();
        let mut fake = self.get();
        fake.inventory.slot = area == ImageArea::EnergySlot;
        let event = if fake.fail.contains(&"image") {
            Event::ImageFailed { id }
        } else {
            let image = if area == ImageArea::Loadouts {
                draw_loadouts(game, !fake.no_loadouts && fake.inventory.page)
            } else {
                ScreenImage::new(area_, game, pattern(area_.width * area_.height))
            };
            Event::Image {
                id,
                image: Arc::new(image.unwrap()),
            }
        };
        fake.answers.push((owner, event));
    }
    fn search(&mut self, owner: MacroId, id: u64, _search: GunSearch) {
        let mut fake = self.get();
        let inventory = &fake.inventory;
        let seen = |area| GunSeen {
            score: 900,
            area: Some(area),
            ..GunSeen::default()
        };
        let mut guns = GunsSeen::default();
        if inventory.open && !fake.no_guns {
            let place = if inventory.slot { SLOT } else { BESIDE };
            if inventory.slot == inventory.lorentz_equipped {
                guns.lorentz = seen(place);
            } else {
                guns.duality = seen(place);
            }
        }
        fake.answers
            .push((owner, Event::GunsSeen { id, seen: guns }));
    }
    fn search_slots(&mut self, owner: MacroId, id: u64, search: SlotSearch) {
        let seen = search_drawn(&search);
        self.get().slots_seen.push(format!("{seen:?}"));
        let answer = (owner, Event::SlotsSeen { id, seen });
        self.get().answers.push(answer);
    }
    fn cursor_showing(&mut self) -> bool {
        self.get().looks += 1;
        self.get().pointer
    }
    fn destiny_keys(&mut self) -> DestinyKeys {
        self.get().keys.clone()
    }
    fn watch_mouse(&mut self, on: bool) {
        self.get().watching = on;
        self.get().travel = 0;
    }
    fn mouse_travel(&mut self) -> u32 {
        self.get().travel
    }
    fn gun_picture(&mut self, gun: Gun) -> Outcome<Option<GunPicture>> {
        self.get().call("gun picture", format!(" {gun:?}"))?;
        Ok(self.get().guns.get(&gun).cloned())
    }
    fn gun_icons(&mut self) -> Option<Vec<GunPicture>> {
        self.get().icons.clone()
    }
    fn save_gun_icons(&mut self, icons: &Vec<GunPicture>) -> Outcome {
        self.get().call("save gun icons", String::new())?;
        self.get().icons = Some(icons.clone());
        Ok(())
    }
    fn load_gun_icons(&mut self) {
        self.get().icon_requests += 1;
    }
    fn save_gun_picture(&mut self, gun: Gun, picture: Option<&GunPicture>) -> Outcome {
        self.get().call("save gun picture", format!(" {gun:?}"))?;
        self.get().guns.remove(&gun);
        self.get().guns.extend(picture.map(|p| (gun, p.clone())));
        Ok(())
    }
    fn set_bindings(&mut self, bindings: Vec<Binding>) {
        self.get().bindings = bindings;
    }
    fn capture_keys(&mut self, on: bool) -> bool {
        self.get().call("capture keys", format!(" {on}")).is_ok()
    }
    fn watch_media(&mut self, number: Option<u64>) -> Outcome {
        self.get().call("watch media ", format!("{number:?}"))
    }
    fn watch_raw_mouse(&mut self, movement: Option<bool>) -> Outcome {
        self.get().call("watch mouse ", format!("{movement:?}"))
    }
    fn set_input_events(&mut self, on: bool) {
        let _ = self.get().call("input events", format!(" {on}"));
    }
    fn held_keys(&mut self) -> Vec<String> {
        let mut held = vec!["KeyW".to_owned()];
        held.extend(self.get().user_holds.iter().cloned());
        held
    }
    fn load_sound(&mut self, path: Option<&str>, volume: u32) -> Outcome {
        self.get().call("load sound", format!(" {path:?} {volume}"))
    }
    fn play_sound(&mut self) -> Outcome {
        self.get().call("play sound", String::new())
    }
    fn scripts(&mut self) -> Outcome<Vec<ScriptInfo>> {
        Ok(Vec::new())
    }
    fn start_script(&mut self, name: &str) -> Outcome {
        self.get().call("start script", format!(" {name}"))
    }
    fn stop_script(&mut self, name: &str) -> Outcome {
        self.get().call("stop script", format!(" {name}"))
    }
    fn stop_scripts(&mut self) {
        let _ = self.get().call("stop scripts", String::new());
    }
    fn add_script(&mut self, file: &Path) -> Outcome {
        self.get()
            .call("add script", format!(" {}", file.display()))
    }
    fn open_scripts(&mut self) -> Outcome {
        self.get().call("open scripts", String::new())
    }
    fn save_settings(&mut self, settings: &Settings) {
        self.get().saved = Some(settings.clone());
    }
    fn finish_saving(&mut self) {
        let _ = self.get().call("save", String::new());
    }
    fn save_bests(&mut self, bests: &Bests) -> Outcome {
        self.get().call("save bests", format!(" {}", bests.len()))
    }
    fn backups(&mut self) -> Outcome<Vec<String>> {
        Ok(vec!["one".into()])
    }
    fn create_backup(&mut self, _settings: &Settings) -> Outcome {
        self.get().call("create backup", String::new())
    }
    fn restore_backup(&mut self, name: &str) -> Outcome<Settings> {
        self.get().call("restore backup", format!(" {name}"))?;
        Ok(Settings::default())
    }
    fn open_backups(&mut self) -> Outcome {
        self.get().call("open backups", String::new())
    }
    fn start_test_log(&mut self) -> Outcome<TestLog> {
        self.get().call("start test log", String::new())?;
        let path = self.get().test_log.clone().ok_or("No folder.")?;
        let fake = self.0.clone();
        let failed = move || fake.lock().unwrap().test_log_failed = true;
        TestLog::start(path, failed).map_err(|error| error.to_string())
    }
    fn open_test_logs(&mut self) -> Outcome {
        self.get().call("open test logs", String::new())
    }
    fn measure_health(&mut self) {
        self.get().measured += 1;
    }
    fn engine_health(&self) -> Option<Value> {
        self.get().engine_asked += 1;
        Some(serde_json::json!({"3074": {"mode": "watching"}}))
    }
    fn now(&self) -> Instant {
        self.get().now.expect("the test sets it")
    }
    fn crash_logs(&mut self) -> Vec<CrashLog> {
        Vec::new()
    }
    fn bungie_key(&mut self) -> Outcome<Option<Secret>> {
        self.get().call("bungie key", String::new())?;
        Ok(self.get().key.clone())
    }
    fn save_bungie_key(&mut self, key: Option<&Secret>) -> Outcome {
        self.get().call("save bungie key", String::new())?;
        self.get().key = key.cloned();
        Ok(())
    }
    fn bungie(&mut self, command: limiter_bungie::Command) {
        self.get().bungie.push(command);
    }
    fn pick_file(&mut self, target: FileTarget) {
        let _ = self.get().call("pick file", format!(" {target:?}"));
    }
}

struct Test {
    controller: Controller,
    world: FakeWorld,
    shared: Arc<Shared>,
    now: Instant,
}

impl Test {
    /// The game is in front and the engine works.
    fn new(settings: Settings) -> Self {
        Self::with(settings, true, |_| {})
    }

    fn with(settings: Settings, admin: bool, prepare: impl FnOnce(&mut Fake)) -> Self {
        let world = FakeWorld::default();
        world.get().game = GameState {
            running: true,
            focused: true,
            in_menu: false,
            window: Some(WINDOW),
        };
        prepare(&mut world.get());
        let shared = Arc::new(Shared::default());
        let now = Instant::now();
        world.get().now = Some(now);
        let start = Start {
            settings,
            bests: Bests::new(),
            admin,
            problems: Vec::new(),
        };
        let controller = Controller::new(Box::new(world.clone()), shared.clone(), start, now);
        let test = Self {
            controller,
            world,
            shared,
            now,
        };
        test.forget();
        test
    }

    fn forget(&self) {
        self.world.get().calls.clear();
        self.world.get().commands.clear();
    }

    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.world.get().calls)
    }

    fn commands(&self) -> Vec<Command> {
        self.world.get().calls.clear();
        std::mem::take(&mut self.world.get().commands)
    }

    fn ui(&mut self, command: UiCommand) {
        assert!(self.controller.message(Message::Ui(command), self.now));
    }

    fn set(&mut self, module: ModuleId, on: bool) {
        self.ui(UiCommand::SetModule { module, on });
    }

    fn fire(&mut self, target: KeyTarget) {
        let event = HotkeyEvent::Fired(target.id());
        self.controller.hotkey(event, self.now);
    }

    fn engine(&mut self, provider: ProviderId, event: EngineEvent) {
        self.net(provider, Notice::Engine(event));
    }

    fn net(&mut self, provider: ProviderId, notice: Notice) {
        let number = self.controller.engine.number;
        let message = Message::Net(number, NetEvent { provider, notice });
        self.controller.message(message, self.now);
    }

    fn focus(&mut self, focused: bool) {
        self.world.get().game.focused = focused;
        self.wait(LOOK_CLOSED);
    }

    /// Lets time pass, with every deadline on the way.
    fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        while self.controller.deadline() <= end {
            self.now = self.controller.deadline().max(self.now);
            self.world.get().now = Some(self.now);
            self.controller.tick(self.now);
            self.answer();
        }
        self.now = end;
        self.world.get().now = Some(end);
    }

    /// Passes on what the screen reader has found.
    fn answer(&mut self) {
        let answers = std::mem::take(&mut self.world.get().answers);
        for (owner, event) in answers {
            self.controller
                .message(Message::Sample(owner, event), self.now);
        }
    }

    /// Presses the bind and lets it go a moment later.
    fn tap(&mut self, module: ModuleId) {
        self.world.get().user_holds = vec!["F6".into()];
        self.fire(bind(module));
        self.wait(Duration::from_millis(50));
        self.world.get().user_holds.clear();
        self.wait(KEY_GAP);
    }

    fn running(&self, id: MacroId) -> bool {
        self.controller.macros.running(id)
    }

    fn last_note(&mut self) -> String {
        let notes = self.snapshot().notifications.clone();
        notes.last().map(|n| n.text.clone()).unwrap_or_default()
    }
    fn snapshot(&mut self) -> Arc<AppSnapshot> {
        self.controller.publish(self.now);
        self.shared.snapshot()
    }
}

fn packet(inbound: bool, length: usize, outcome: PacketOutcome) -> EngineEvent {
    EngineEvent::Packet {
        remote: ([1, 2, 3, 4], 30_000).into(),
        inbound,
        length,
        outcome,
    }
}

fn bind(module: ModuleId) -> KeyTarget {
    KeyTarget::Bind(BindAction::Module(module))
}

/// Profile 1 clicks loadout 2 for a long time and ends on loadout 1.
fn swap_settings() -> Settings {
    let mut settings = Settings::default();
    let profile = &mut settings.swaps.profiles[0];
    profile.end_on = limiter_model::SwapEnd::Time;
    profile.duration_ms = 60_000;
    profile.slots[1].enabled = true;
    settings
}

#[test]
fn every_switch_module_reaches_its_switch() {
    use Switch::*;
    let expected = [
        (ModuleId::Dl3074, PveInbound),
        (ModuleId::Ul3074, PveOutbound),
        (ModuleId::SlowDl3074, PveSlowInbound),
        (ModuleId::SlowUl3074, PveSlowOutbound),
        (ModuleId::AltDl3074, PveAltInbound),
        (ModuleId::AltUl3074, PveAltOutbound),
        (ModuleId::Perma3074, Perma),
        (ModuleId::Motes3074, Motes),
        (ModuleId::Dl27k, PvpInbound),
        (ModuleId::Ul27k, PvpOutbound),
        (ModuleId::AltDl27k, PvpAltInbound),
        (ModuleId::AltUl27k, PvpAltOutbound),
        (ModuleId::Revive27k, Revive),
        (ModuleId::Solo27k, Solo),
        (ModuleId::Block7500, Api),
        (ModuleId::Block30k, Instance),
        (ModuleId::RateLimit30k, RateLimit),
        (ModuleId::Slow30k, Slow30k),
        (ModuleId::Ron30k, Ron30k),
        (ModuleId::AutoJoin, AutoJoin),
        (ModuleId::Infinite30k, Infinite30k),
    ];
    let mut test = Test::new(Settings::default());
    for (module, switch) in expected {
        test.fire(bind(module));
        assert_eq!(test.commands(), [Command::Set(switch, true)]);
        assert_eq!(test.snapshot().module(module).active_since, Some(test.now));
        test.fire(bind(module));
        assert_eq!(test.commands(), [Command::Set(switch, false)]);
        assert!(!test.snapshot().module(module).is_active());
    }
    // The rest is covered by the next two tests and those for the macros that
    // press keys.
    assert_eq!(expected.len() + 3 + 6, ModuleId::ALL.len());
}

#[test]
fn every_one_shot_command_is_sent_once() {
    let mut test = Test::new(Settings::default());
    let flush = Command::Flush {
        provider: ProviderId::Xbox3074,
        inbound: None,
    };
    for (module, command) in [
        (ModuleId::Reinject3074, flush),
        (ModuleId::Weasel, Command::Reset7500),
        (ModuleId::Reconnect30k, Command::Reconnect),
    ] {
        test.fire(bind(module));
        assert_eq!(test.commands(), [command]);
        test.ui(UiCommand::TriggerModule(module));
        assert_eq!(test.commands(), [command]);
    }
}

#[test]
fn every_macro_module_runs_its_macro() {
    let mut settings = swap_settings();
    settings.swaps.skip = settings.swaps.profiles[0].clone();
    let mut test = Test::new(settings);

    test.fire(bind(ModuleId::LoadManipulation));
    assert_eq!(test.commands(), [Command::Set(Switch::LoadHold, true)]);
    let state = test.snapshot().module(ModuleId::LoadManipulation);
    assert_eq!(state.ends_at, Some(test.now + Duration::from_secs(3)));
    test.wait(Duration::from_secs(3));
    assert_eq!(test.commands(), [Command::Set(Switch::LoadHold, false)]);

    let module = ModuleId::DialogueSkip;
    test.fire(bind(module));
    assert!(test.controller.macros.running(MacroId::Dialogue));
    assert!(test.snapshot().module(module).is_active());
    test.fire(bind(module));
    assert!(!test.controller.macros.running(MacroId::Dialogue));

    let module = ModuleId::GamePause;
    test.fire(bind(module));
    assert!(test.snapshot().module(module).is_active());
    test.fire(bind(module));
    assert!(!test.snapshot().module(module).is_active());
    assert!(!test.world.get().frozen);
}

#[test]
fn the_engine_gets_every_module_and_setting_at_the_start() {
    let mut test = Test::new(Settings::default());
    test.controller.start_engine(test.now);
    let commands = test.commands();
    for module in limiter_core::ModuleId::ALL {
        assert!(commands.contains(&Command::Enable(module, true)));
    }
    for command in configure::engine(&Settings::default()) {
        assert!(commands.contains(&command), "{command:?}");
    }
}

#[test]
fn changed_settings_apply_at_once() {
    let mut test = Test::new(Settings::default());
    let mut settings = Settings::default();
    settings.modules.p30k.slow_delay_secs = 2.0;
    settings.modules.p3074.hold.buffering = false;
    settings.modules.size_filters.p27k.on = true;
    settings.general.volume = 55;
    settings.modules.load_manipulation.duration_secs = 9.0;
    settings.set_chord(bind(ModuleId::Dl3074), Chord::new(["F6"]));
    test.ui(UiCommand::SettingsChanged(Box::new(settings.clone())));
    assert_eq!(test.world.get().saved.as_ref(), Some(&settings));
    assert_eq!(test.world.get().bindings.len(), 1);
    let calls = test.world.get().calls.clone();
    assert!(calls.contains(&"load sound None 55".to_owned()));
    let delay = Duration::from_secs(2);
    assert_eq!(
        test.commands(),
        [
            Command::Configure(Config::Slow30k { delay }),
            Command::SetOption(ModuleOption::PveBuffer, false),
            Command::Set(Switch::SizeFilter27k, true),
        ],
        "only what changed"
    );
    test.fire(bind(ModuleId::LoadManipulation));
    let ends_at = test.snapshot().module(ModuleId::LoadManipulation).ends_at;
    assert_eq!(ends_at, Some(test.now + Duration::from_secs(9)));

    // A busy macro gets its new settings once it has ended.
    settings.modules.load_manipulation.duration_secs = 1.0;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    assert_eq!(
        test.snapshot().module(ModuleId::LoadManipulation).ends_at,
        ends_at
    );
    test.fire(bind(ModuleId::LoadManipulation));
    test.fire(bind(ModuleId::LoadManipulation));
    let ends_at = test.snapshot().module(ModuleId::LoadManipulation).ends_at;
    assert_eq!(ends_at, Some(test.now + Duration::from_secs(1)));
}

#[test]
fn game_pause_works_without_focus_and_ignores_it() {
    let mut test = Test::new(Settings::default());
    test.focus(false);
    test.fire(bind(ModuleId::GamePause));
    assert!(test.world.get().frozen);
    test.focus(true);
    test.focus(false);
    test.wait(Duration::from_secs(7200));
    assert!(test.world.get().frozen, "no breaks and no time limit");
    assert!(!test.calls().contains(&"resume".to_owned()));
    test.fire(bind(ModuleId::GamePause));
    assert!(!test.world.get().frozen);
}

#[test]
fn losing_focus_stops_the_other_macros() {
    let mut test = Test::new(Settings::default());
    test.set(ModuleId::LoadManipulation, true);
    test.commands();
    test.focus(false);
    assert!(!test.controller.is_on(ModuleId::LoadManipulation));
    assert!(!test.world.get().frozen);
    assert_eq!(test.commands(), [Command::Set(Switch::LoadHold, false)]);
}

#[test]
fn a_failed_freeze_is_reported_and_leaves_nothing_on() {
    let mut test = Test::with(Settings::default(), true, |fake| fake.fail.push("freeze"));
    test.set(ModuleId::GamePause, true);
    assert!(!test.controller.is_on(ModuleId::GamePause));
    assert!(test.controller.frozen_by.is_empty());
    assert_eq!(test.snapshot().errors[0].message, "freeze failed.");
}

#[test]
fn cancelling_a_swap_releases_keys_and_blocks() {
    let mut test = Test::new(swap_settings());
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    test.fire(swap);
    assert_eq!(test.commands(), [Command::Set(Switch::PveOutbound, true)]);
    test.wait(Duration::from_secs(2));
    // Stop while the mouse button is down.
    while test.world.get().held.is_empty() {
        test.wait(Duration::from_millis(1));
    }
    let snapshot = test.snapshot();
    assert!(snapshot.swap.unwrap().done > 0);
    // Loadout 2, where it was seen.
    let calls = test.calls();
    assert!(first_move_is_to(&calls, WINDOW, 1), "{calls:?}");
    test.commands();
    test.fire(swap);
    assert!(test.world.get().held.is_empty());
    assert_eq!(test.commands(), [Command::Set(Switch::PveOutbound, false)]);
    assert_eq!(test.snapshot().swap, None);
}

#[test]
fn input_never_goes_to_another_window() {
    let mut test = Test::new(swap_settings());
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    test.wait(Duration::from_secs(1));
    test.calls();
    // The controller has not noticed yet.
    test.world.get().game.focused = false;
    test.wait(Duration::from_millis(90));
    assert!(!test.controller.macros.running(MacroId::Swap));
    assert!(test.world.get().held.is_empty());
    assert!(test.controller.switch_since(Switch::PveOutbound).is_none());
    let sent = |calls: Vec<String>| {
        let acts = |c: &String| ["press", "click", "move"].iter().any(|a| c.starts_with(a));
        calls.into_iter().filter(acts).count()
    };
    assert_eq!(sent(test.calls()), 0);
}

#[test]
fn a_macro_stops_if_its_input_is_refused() {
    let mut test = Test::with(swap_settings(), true, |fake| fake.fail.push("press"));
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    test.wait(Duration::from_secs(1));
    assert!(!test.controller.macros.running(MacroId::Swap));
    assert!(test.controller.switch_since(Switch::PveOutbound).is_none());
    assert_eq!(test.snapshot().errors[0].message, "press failed.");
}

#[test]
fn shutdown_does_every_step_in_order() {
    let steps = [
        "resume",
        "release all",
        "stop scripts",
        "stop engine",
        "save",
    ];
    // Without trouble, with errors, and with a panic in each step.
    for trouble in std::iter::once(None).chain(steps.iter().map(|s| Some(*s))) {
        for panics in [false, true] {
            let mut test = Test::new(swap_settings());
            test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
            test.set(ModuleId::Dl27k, true);
            test.set(ModuleId::GamePause, true);
            test.forget();
            if let Some(step) = trouble {
                let mut fake = test.world.get();
                let list = if panics {
                    &mut fake.panic
                } else {
                    &mut fake.fail
                };
                list.push(step);
            }
            test.controller.shutdown(test.now);
            let calls = test.calls();
            let at = |name: &str| calls.iter().rposition(|call| call == name);
            let order: Vec<_> = steps.iter().map(|step| at(step)).collect();
            assert!(order.iter().all(Option::is_some), "{trouble:?}: {calls:?}");
            assert!(order.is_sorted(), "{trouble:?}: {calls:?}");
            let unblock = at("send Set(PveOutbound, false)");
            assert!(unblock.is_some() && unblock < at("stop engine"));
            let untick = at("send Set(PvpInbound, false)");
            assert!(untick.is_some() && untick < at("stop engine"));
        }
    }
}

#[test]
fn a_crash_in_the_controller_still_shuts_down() {
    let test = Test::with(Settings::default(), true, |fake| {
        fake.panic.push("play sound");
    });
    let (sender, messages) = crossbeam_channel::unbounded();
    let module = ModuleId::Dl3074;
    let command = UiCommand::SetModule { module, on: true };
    sender.send(Message::Ui(command)).unwrap();
    assert!(!run(test.controller, &messages, never()));
    assert!(test.world.get().calls.contains(&"stop engine".to_owned()));
    assert!(test.world.get().calls.contains(&"save".to_owned()));
    assert_eq!(test.shared.take_events(), [AppEvent::Quit]);
}

#[test]
fn without_administrator_rights_the_app_says_so() {
    let mut test = Test::with(Settings::default(), false, |_| {});
    let snapshot = test.snapshot();
    assert_eq!(snapshot.driver, DriverState::Failed(NO_ADMIN.into()));
    assert!(!snapshot.admin);
    test.set(ModuleId::Dl3074, true);
    assert!(!test.controller.is_on(ModuleId::Dl3074));
    assert_eq!(test.commands(), []);
}

#[test]
fn a_missing_driver_is_reported_and_tried_again() {
    let mut test = Test::with(swap_settings(), true, |fake| {
        fake.fail.push("start engine");
    });
    let failed = DriverState::Failed("start engine failed.".into());
    assert_eq!(test.snapshot().driver, failed);
    // A swap that needs a block does not run without it.
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    assert!(!test.controller.macros.running(MacroId::Swap));
    assert!(test.world.get().held.is_empty());

    test.world.get().fail.clear();
    test.set(ModuleId::Dl3074, true);
    assert!(test.controller.is_on(ModuleId::Dl3074));
    test.net(ProviderId::Xbox3074, Notice::CaptureStarted);
    assert_eq!(test.snapshot().driver, DriverState::Running);
}

#[test]
fn a_driver_error_turns_modules_off_and_shows_why() {
    let mut test = Test::new(Settings::default());
    test.set(ModuleId::Dl3074, true);
    let provider = ProviderId::Xbox3074;
    test.net(provider, Notice::Error(NetError::DriverMissing));
    test.engine(
        provider,
        EngineEvent::SwitchChanged {
            switch: Switch::PveInbound,
            on: false,
            reason: Reason::ModuleDisabled,
        },
    );
    let snapshot = test.snapshot();
    assert!(!snapshot.module(ModuleId::Dl3074).is_active());
    let text = NetError::DriverMissing.to_string();
    assert_eq!(snapshot.driver, DriverState::Failed(text.clone()));
    assert_eq!(snapshot.errors.len(), 1);
    assert_eq!(snapshot.errors[0].message, text);
    test.ui(UiCommand::DismissError(snapshot.errors[0].id));
    assert!(test.snapshot().errors.is_empty());

    test.set(ModuleId::Block30k, true);
    test.net(ProviderId::Tcp30k, Notice::Error(NetError::WorkerCrashed));
    assert!(!test.controller.is_on(ModuleId::Block30k));
}

#[test]
fn old_answers_from_the_engine_change_nothing() {
    let mut test = Test::new(Settings::default());
    let answer = |on, reason| EngineEvent::SwitchChanged {
        switch: Switch::PveInbound,
        on,
        reason,
    };
    let provider = ProviderId::Xbox3074;
    test.set(ModuleId::Dl3074, true);
    test.set(ModuleId::Dl3074, false);
    test.engine(provider, answer(true, Reason::Command));
    assert!(!test.controller.is_on(ModuleId::Dl3074));
    test.engine(provider, answer(false, Reason::Command));

    // It timed out just before it was ticked again.
    test.set(ModuleId::Dl3074, true);
    test.engine(provider, answer(false, Reason::TimedOut));
    assert!(!test.controller.is_on(ModuleId::Dl3074));
    test.engine(provider, answer(true, Reason::Command));
    assert!(test.controller.is_on(ModuleId::Dl3074));

    // Events from an engine that has been replaced.
    let notice = Notice::Engine(answer(false, Reason::TimedOut));
    let event = NetEvent { provider, notice };
    test.controller.message(Message::Net(0, event), test.now);
    assert!(test.controller.is_on(ModuleId::Dl3074));
}

#[test]
fn a_macro_leaves_what_the_user_took_over() {
    let mut test = Test::new(swap_settings());
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    test.set(ModuleId::Ul3074, false);
    test.set(ModuleId::Ul3074, true);
    test.commands();
    test.ui(UiCommand::StopSwap);
    assert!(test.controller.is_on(ModuleId::Ul3074));
    assert_eq!(test.commands(), []);
}

/// The new rows of the log, without the time.
fn logged(test: &mut Test) -> Vec<(Option<Port>, String, LogChange, LogCause)> {
    let rows = test.snapshot().log.clone();
    test.ui(UiCommand::ClearLog);
    let row = |row: &Arc<LogRow>| (row.port, row.name.clone(), row.change, row.cause);
    rows.iter().map(row).collect()
}

#[test]
fn the_log_says_what_changed_and_why() {
    use LogCause::{Automatic, Key, Macro, Ui};
    use LogChange::{Off, On, Used};
    let row = |port, name: &str, change, cause| (port, name.to_owned(), change, cause);
    let p3074 = Some(Port::P3074);
    let mut test = Test::new(swap_settings());
    assert_eq!(logged(&mut test), [], "starting up is no change");

    test.fire(bind(ModuleId::Dl3074));
    test.set(ModuleId::Dl3074, false);
    test.set(ModuleId::Dl3074, false);
    test.fire(bind(ModuleId::Reinject3074));
    assert_eq!(
        logged(&mut test),
        [
            row(p3074, "3074 DL", On, Key),
            row(p3074, "3074 DL", Off, Ui),
            row(p3074, "Reinject", Used, Key),
        ]
    );

    // An automatic untick, and the answers to commands.
    test.fire(bind(ModuleId::Block7500));
    for (on, reason) in [(true, Reason::Command), (false, Reason::TimedOut)] {
        let switch = Switch::Api;
        let event = EngineEvent::SwitchChanged { switch, on, reason };
        test.engine(ProviderId::Tcp7500, event);
    }
    let p7500 = Some(Port::P7500);
    assert_eq!(
        logged(&mut test),
        [
            row(p7500, "7500", On, Key),
            row(p7500, "7500", Off, Automatic),
        ]
    );

    // A swap holds a port. A macro with a time limit ends by itself.
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    test.ui(UiCommand::StopSwap);
    test.fire(bind(ModuleId::LoadManipulation));
    test.wait(Duration::from_secs(4));
    test.fire(bind(ModuleId::GamePause));
    test.set(ModuleId::GamePause, false);
    let p30k = Some(Port::P30k);
    assert_eq!(
        logged(&mut test),
        [
            row(p3074, "3074 UL", On, Macro),
            row(p3074, "3074 UL", Off, Macro),
            row(p30k, "Load Manipulation", On, Key),
            row(p30k, "Load Manipulation", Off, Automatic),
            row(None, "Game Pause", On, Key),
            row(None, "Game Pause", Off, Ui),
        ]
    );

    // Size filters are settings. A failure turns off what else was on.
    let mut settings = swap_settings();
    settings.modules.size_filters.p27k.on = true;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    give_up(&mut test, Switch::SizeFilter27k);
    let p27k = Some(Port::P27k);
    assert_eq!(
        logged(&mut test),
        [
            row(p27k, "Size filter", On, Ui),
            row(p27k, "Size filter", Off, Automatic),
        ]
    );
}

#[test]
fn windows_are_logged_but_cannot_fill_the_log() {
    let mut test = Test::new(Settings::default());
    let change = |opened| UiCommand::WindowChanged {
        window: AppWindow::Overlay,
        opened,
        reason: WindowReason::Recreated,
    };
    let cause = LogCause::Window(WindowReason::Recreated);
    test.ui(change(true));
    let row = (None, "Overlay window".into(), LogChange::Opened, cause);
    assert_eq!(logged(&mut test), [row]);

    for n in 0..100 {
        test.ui(change(n % 2 == 0));
    }
    let rows = logged(&mut test);
    assert_eq!(rows.len(), 11);
    assert_eq!(rows[10].1, "Overlay window, repeating");
    // Other windows still count, and later so does this one.
    test.ui(UiCommand::WindowChanged {
        window: AppWindow::Run,
        opened: false,
        reason: WindowReason::User,
    });
    assert_eq!(logged(&mut test).len(), 1);
    test.wait(WINDOW_ROWS_TIME);
    test.ui(change(false));
    assert_eq!(logged(&mut test)[0].1, "Overlay window");
}

#[test]
fn traffic_is_counted_but_not_logged() {
    let mut test = Test::new(Settings::default());
    for _ in 0..100 {
        let event = packet(true, 100, PacketOutcome::Passed);
        test.engine(ProviderId::Tcp30k, event);
    }
    test.wait(Duration::from_secs(1));
    let snapshot = test.snapshot();
    assert!(snapshot.log.is_empty());
    assert_eq!(snapshot.port_stats(Port::P30k).download_bytes, 10_000);

    let mut settings = Settings::default();
    settings.general.traffic_log = false;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    test.fire(bind(ModuleId::Dl3074));
    assert!(test.snapshot().log.is_empty());
}

#[test]
fn the_instance_display_follows_the_30k_connection() {
    let mut settings = Settings::default();
    settings.overlay.run_timer.enabled = true;
    let mut test = Test::new(settings);
    let id = ProviderId::Tcp30k;
    let greet = |test: &mut Test, n: u8| {
        let remote = ([1, 2, 3, n], 30_000).into();
        test.engine(id, EngineEvent::NewInstance { remote });
        test.now
    };
    assert_eq!(test.snapshot().instance.since, None);
    let start = greet(&mut test, 4);
    let instance = test.snapshot().instance.clone();
    assert_eq!(instance.since, Some(start));
    assert_eq!(instance.server.as_deref(), Some("1.2.3.4:30000"));

    test.wait(Duration::from_secs(10));
    let remote = ([1, 2, 3, 4], 30_000).into();
    test.engine(id, EngineEvent::Reconnected { remote });
    test.wait(Duration::from_secs(5));
    let reset = greet(&mut test, 5);
    let snapshot = test.snapshot();
    assert_eq!(snapshot.instance.since, Some(start), "our own reset");
    // The run timer starts again with each connection.
    assert_eq!(snapshot.run_timer.running_since, Some(reset));

    test.wait(Duration::from_secs(20));
    let next = greet(&mut test, 6);
    let snapshot = test.snapshot();
    assert_eq!(snapshot.instance.since, Some(next));
    assert_eq!(snapshot.run_timer.running_since, Some(next));
    test.wait(Duration::from_secs(7));
    test.ui(UiCommand::FinishRun);
    assert_eq!(test.snapshot().run_best, Some(Duration::from_secs(7)));

    // Silence ends it, and so does closing the game.
    test.wait(Duration::from_secs(60));
    assert_eq!(test.snapshot().instance.since, None);
    test.engine(id, packet(true, 10, PacketOutcome::Passed));
    assert!(test.snapshot().instance.joined_late);
    test.world.get().game = GameState::default();
    test.wait(LOOK_CLOSED);
    assert_eq!(test.snapshot().instance.server, None);
}

#[test]
fn bungie_is_left_alone_without_a_key() {
    use limiter_bungie::Command::{Account, Playing, Refresh};
    let mut test = Test::new(Settings::default());
    let mut settings = Settings::default();
    settings.general.bungie_name = "Me#0042".into();
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    test.ui(UiCommand::RefreshBungie);
    test.ui(UiCommand::OpenRun(Some(5)));
    test.ui(UiCommand::OpenPlayer(Some(1)));
    test.world.get().game = GameState::default();
    test.wait(LOOK_CLOSED);
    assert_eq!(test.world.get().bungie, []);

    let key = Secret::new("0123456789abcdef0123456789abcdef");
    let account = |key: Option<&Secret>, name: &str| Account {
        key: key.cloned(),
        name: name.into(),
    };
    test.ui(UiCommand::SetBungieKey(Some(key.clone())));
    let sent = std::mem::take(&mut test.world.get().bungie);
    let expected = [account(Some(&key), "Me#0042"), Playing(false), Refresh];
    assert_eq!(sent, expected);
    for run in [Some(5), None] {
        test.ui(UiCommand::OpenRun(run));
        let sent = std::mem::take(&mut test.world.get().bungie);
        assert_eq!(sent, [limiter_bungie::Command::OpenRun(run)]);
    }
    for player in [Some(1), None] {
        test.ui(UiCommand::OpenPlayer(player));
        let sent = std::mem::take(&mut test.world.get().bungie);
        assert_eq!(sent, [limiter_bungie::Command::OpenPlayer(player)]);
    }
    let state = BungieState {
        fireteam: Some(vec!["Friend".into()]),
        ..BungieState::default()
    };
    let message = Message::Bungie(state);
    test.controller.message(message, test.now);
    assert!(test.snapshot().bungie.fireteam.is_some());
    let saved = serde_json::to_string(test.world.get().saved.as_ref().unwrap()).unwrap();
    assert!(!saved.contains(key.expose()) && saved.contains("Me#0042"));
    assert!(!format!("{:?}", test.snapshot()).contains(key.expose()));

    // A mistake changes nothing and is not repeated in the message.
    test.ui(UiCommand::SetBungieKey(Some(Secret::new("my key!"))));
    let snapshot = test.snapshot();
    assert!(snapshot.bungie_key && test.world.get().bungie.is_empty());
    assert!(!snapshot.errors[0].message.contains("my key!"));

    // Removed: what was known is gone, and late answers do not bring it back.
    test.ui(UiCommand::SetBungieKey(None));
    let late = Message::Bungie(BungieState {
        fireteam: Some(Vec::new()),
        ..BungieState::default()
    });
    test.controller.message(late, test.now);
    assert_eq!(*test.snapshot().bungie, BungieState::default());
    assert!(!test.snapshot().bungie_key);
    assert_eq!(test.world.get().key, None);
    let sent = std::mem::take(&mut test.world.get().bungie);
    assert_eq!(sent, [account(None, "Me#0042")]);
    test.ui(UiCommand::RefreshBungie);
    assert_eq!(test.world.get().bungie, []);
}

#[test]
fn a_saved_bungie_key_is_used_from_the_start() {
    use limiter_bungie::Command::{Account, Playing};
    let key = Secret::new("0123456789abcdef0123456789abcdef");
    let test = Test::with(Settings::default(), true, |f| f.key = Some(key.clone()));
    let name = String::new();
    let account = Account {
        key: Some(key),
        name,
    };
    assert_eq!(test.world.get().bungie, [account, Playing(true)]);

    let mut test = Test::with(Settings::default(), true, |f| f.fail = vec!["bungie key"]);
    assert_eq!(test.world.get().bungie, []);
    assert_eq!(test.snapshot().errors.len(), 1);
}

/// From a packet to what the overlay reads.
#[test]
fn speeds_reach_the_snapshot_that_the_net_monitor_draws() {
    let mut test = Test::new(Settings::default());
    for provider in [ProviderId::Xbox3074, ProviderId::Players27k] {
        test.engine(provider, packet(true, 1000, PacketOutcome::Passed));
        test.engine(provider, packet(false, 500, PacketOutcome::Passed));
    }
    test.wait(Duration::from_millis(700));
    let published = test.shared.snapshot();
    assert!(published.game.running && published.game.focused);
    for port in [Port::P3074, Port::P27k] {
        assert!(published.rate(port).download > 0.0, "{port:?}");
        assert!(published.rate(port).upload > 0.0, "{port:?}");
    }
}
#[test]
fn a_new_instance_starts_what_runs_by_itself() {
    let mut settings = swap_settings();
    settings.modules.load_manipulation.auto_every_load = true;
    settings.modules.dialogue_skip.enabled = true;
    settings.overlay.run_timer.enabled = true;
    settings.swaps.skip = settings.swaps.profiles[0].clone();
    let mut test = Test::new(settings);
    let remote = ([1, 2, 3, 4], 30_000).into();
    test.engine(ProviderId::Tcp30k, EngineEvent::NewInstance { remote });
    assert_eq!(test.commands(), [Command::Set(Switch::LoadHold, true)]);
    let snapshot = test.snapshot();
    assert_eq!(snapshot.activity_timer.running_since, Some(test.now));
    assert_eq!(snapshot.run_timer.running_since, Some(test.now));
    assert!(snapshot.module(ModuleId::DialogueSkip).is_active());

    // Once the load is let go, the marker packet starts the Skip profile.
    test.wait(Duration::from_secs(4));
    test.calls();
    test.engine(ProviderId::Tcp30k, packet(true, 114, PacketOutcome::Passed));
    test.wait(Duration::from_millis(50));
    let inventory = format!("press {:?}", Input::Key(0x70));
    assert!(test.calls().contains(&inventory));

    test.ui(UiCommand::FinishRun);
    assert!(test.calls().contains(&"save bests 1".to_owned()));
    let best = test.snapshot().run_best.unwrap();
    assert!(best >= Duration::from_secs(4));
    test.ui(UiCommand::ClearPersonalBest);
    assert_eq!(test.snapshot().run_best, None);
}

#[test]
fn timers_and_their_binds_work_while_the_overlay_is_hidden() {
    let arm = KeyTarget::Bind(BindAction::ArmTimer);
    let pause = KeyTarget::Bind(BindAction::PauseTimer);
    let registered = |test: &Test, target: KeyTarget| {
        let world = test.world.get();
        world.bindings.iter().any(|b| b.id == target.id())
    };
    let mut settings = Settings::default();
    settings.set_chord(arm, Chord::new(["F5"]));
    settings.set_chord(pause, Chord::new(["F6"]));
    let mut test = Test::new(settings.clone());
    let greet = |test: &mut Test| {
        let remote = ([1, 2, 3, 4], 30_000).into();
        test.engine(ProviderId::Tcp30k, EngineEvent::NewInstance { remote });
    };
    greet(&mut test);
    assert_eq!(test.snapshot().run_timer.running_since, None);

    settings.overlay.run_timer.enabled = true;
    settings.overlay.first_input_timer.enabled = true;
    test.ui(UiCommand::SettingsChanged(Box::new(settings.clone())));
    assert!(registered(&test, arm) && registered(&test, pause));
    test.ui(UiCommand::RestartRun);
    let start = test.now;
    test.fire(arm);
    assert!(test.snapshot().first_input_timer.armed);

    // Hidden with the eye button.
    settings.overlay.visible = false;
    test.ui(UiCommand::SettingsChanged(Box::new(settings.clone())));
    assert!(registered(&test, arm) && registered(&test, pause));
    let event = HotkeyEvent::Input {
        key: Key::from_vk(0x57),
        down: true,
        cursor: (30, 40),
    };
    test.controller.hotkey(event, test.now);
    let snapshot = test.snapshot();
    assert_eq!(snapshot.run_timer.running_since, Some(start));
    assert_eq!(snapshot.first_input_timer.running_since, Some(start));

    // Hidden because Destiny is not in front.
    test.focus(false);
    test.focus(true);
    let snapshot = test.snapshot();
    assert_eq!(snapshot.run_timer.running_since, Some(start));
    assert_eq!(snapshot.first_input_timer.running_since, Some(start));
    test.fire(pause);
    let paused = test.snapshot().first_input_timer;
    assert_eq!(paused.running_since, None);
    assert_eq!(paused.accumulated, test.now - start);
    test.ui(UiCommand::FinishRun);
    assert_eq!(test.snapshot().run_best, Some(test.now - start));

    // Their own switches do turn them off.
    test.fire(pause);
    test.ui(UiCommand::RestartRun);
    settings.overlay.run_timer.enabled = false;
    settings.overlay.first_input_timer.enabled = false;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    let snapshot = test.snapshot();
    assert_eq!(snapshot.run_timer.running_since, None);
    assert_eq!(snapshot.first_input_timer.running_since, None);
    assert!(!registered(&test, arm) && !registered(&test, pause));
}

#[test]
fn points_are_captured_one_by_one_or_all_at_once() {
    let mut test = Test::new(Settings::default());
    let profile = SwapProfileId::Numbered(1);
    let key = |test: &mut Test, vk: u16, down: bool| {
        let event = HotkeyEvent::Input {
            key: Key::from_vk(vk),
            down,
            cursor: (30, 40),
        };
        test.controller.hotkey(event, test.now);
    };
    let point = PixelPoint {
        x: 30,
        y: 40,
        color: limiter_model::Rgb(1, 2, 3),
    };
    // Twice, since the release of F2 comes too late to be seen.
    for slot in [4, 5] {
        let target = PixelTarget::Slot { profile, slot };
        test.ui(UiCommand::StartPixelCapture(target));
        assert!(test.calls().contains(&"input events true".to_owned()));
        key(&mut test, 0x71, true);
        assert_eq!(
            test.shared.take_events(),
            [
                AppEvent::PixelCaptured { target, point },
                AppEvent::CaptureEnded
            ]
        );
        assert_eq!(test.calls(), ["input events false"]);
    }

    test.ui(UiCommand::StartPixelCapture(PixelTarget::AllSlots {
        profile,
    }));
    key(&mut test, 0xA0, true);
    key(&mut test, 0x30, true);
    for _ in 0..20 {
        key(&mut test, 1, true);
        key(&mut test, 1, false);
    }
    let events = test.shared.take_events();
    assert_eq!(events.len(), 21);
    let target = PixelTarget::Slot { profile, slot: 19 };
    assert_eq!(events[19], AppEvent::PixelCaptured { target, point });
    assert_eq!(events[20], AppEvent::CaptureEnded);
}

#[test]
fn keys_are_captured_for_the_ui() {
    let mut test = Test::new(Settings::default());
    let target = bind(ModuleId::Dl3074);
    test.ui(UiCommand::StartKeyCapture(target));
    assert_eq!(test.calls(), ["capture keys true"]);
    let chord = |names: &[&str]| KeyChord::from_names(names).unwrap();
    test.controller
        .hotkey(HotkeyEvent::Captured(chord(&["LControl", "F5"])), test.now);
    let expected = AppEvent::KeyCaptured {
        target,
        chord: Chord::new(["LControl", "F5"]),
    };
    assert_eq!(test.shared.take_events(), [expected]);

    // The game's own keys are single keys.
    let target = KeyTarget::Game(limiter_model::GameKey::Inventory);
    test.ui(UiCommand::StartKeyCapture(target));
    test.controller
        .hotkey(HotkeyEvent::Captured(chord(&["LControl", "F5"])), test.now);
    assert_eq!(test.shared.take_events(), [AppEvent::CaptureEnded]);

    test.ui(UiCommand::StartKeyCapture(target));
    test.calls();
    test.ui(UiCommand::CancelCapture);
    assert_eq!(test.calls(), ["capture keys false"]);
}

#[test]
fn restoring_a_backup_saves_the_current_settings_first() {
    let mut test = Test::new(Settings::default());
    test.ui(UiCommand::RestoreBackup("one".into()));
    assert_eq!(test.calls(), ["create backup", "restore backup one"]);
    let settings = Box::new(Settings::default());
    assert_eq!(
        test.shared.take_events(),
        [AppEvent::SettingsReplaced(settings)]
    );

    test.world.get().fail.push("create backup");
    test.ui(UiCommand::RestoreBackup("one".into()));
    assert_eq!(test.calls(), ["create backup"], "nothing is restored");
    assert_eq!(test.shared.take_events(), []);
}

#[test]
fn picked_files_go_to_the_ui_or_the_script_folder() {
    let mut test = Test::new(Settings::default());
    let mut pick = |target, path: Option<&str>| {
        test.ui(UiCommand::PickFile(target));
        test.ui(UiCommand::PickFile(target));
        let calls = test.calls();
        assert_eq!(calls, [format!("pick file {target:?}")], "one at a time");
        let path = path.map(PathBuf::from);
        test.controller
            .message(Message::Picked(target, Ok(path)), test.now);
        (test.shared.take_events(), test.calls())
    };
    let (events, _) = pick(FileTarget::TickSound, Some("C:\\a.wav"));
    let expected = AppEvent::FilePicked {
        target: FileTarget::TickSound,
        path: "C:\\a.wav".into(),
    };
    assert_eq!(events, [expected]);
    let (events, calls) = pick(FileTarget::Script, Some("C:\\a.ahk"));
    assert_eq!(events, []);
    assert_eq!(calls, ["add script C:\\a.ahk"]);
    let (events, calls) = pick(FileTarget::CrosshairImage, None);
    assert!(events.is_empty() && calls.is_empty());
}

#[test]
fn closing_the_game_ends_the_pause() {
    let mut test = Test::new(Settings::default());
    test.set(ModuleId::GamePause, true);
    test.world.get().game = GameState::default();
    test.wait(LOOK_CLOSED);
    assert!(!test.controller.is_on(ModuleId::GamePause));
    assert!(!test.world.get().frozen);
}

#[test]
fn an_idle_app_sleeps() {
    let mut test = Test::new(Settings::default());
    test.wait(Duration::from_secs(1));
    let wait = test.controller.deadline() - test.now;
    assert!(wait > Duration::ZERO && wait <= LOOK_IDLE);
    assert!(!test.controller.needs_precision());
    test.world.get().game = GameState::default();
    test.wait(Duration::from_secs(5));
    let before = test.shared.snapshot();
    test.wait(Duration::from_secs(5));
    assert!(Arc::ptr_eq(&before, &test.shared.snapshot()), "no redraws");
}

/// What the engine reports when it gives up while this switch is on.
fn give_up(test: &mut Test, switch: Switch) {
    let (module, provider) = (switch.module(), switch.module().provider());
    test.net(provider, Notice::CaptureStopped);
    test.net(provider, Notice::Error(NetError::DriverBlocked));
    test.engine(provider, EngineEvent::ModuleEnabled { module, on: false });
    let reason = Reason::ModuleDisabled;
    let on = false;
    test.engine(provider, EngineEvent::SwitchChanged { switch, on, reason });
}

fn enables(commands: &[Command]) -> Vec<limiter_core::ModuleId> {
    let module = |command: &Command| match command {
        Command::Enable(module, true) => Some(*module),
        _ => None,
    };
    commands.iter().filter_map(module).collect()
}

#[test]
fn after_a_failed_open_only_that_provider_is_off_and_tried_again() {
    let mut test = Test::new(Settings::default());
    for provider in ProviderId::ALL {
        test.net(provider, Notice::CaptureStarted);
    }
    test.set(ModuleId::Dl3074, true);
    test.set(ModuleId::Dl27k, true);
    give_up(&mut test, Switch::PveInbound);
    let snapshot = test.snapshot();
    assert!(!snapshot.module(ModuleId::Dl3074).is_active());
    assert!(snapshot.module(ModuleId::Dl27k).is_active());
    let text = NetError::DriverBlocked.to_string();
    assert_eq!(snapshot.errors[0].message, text);
    assert_eq!(snapshot.driver, DriverState::Failed(text));

    test.forget();
    test.set(ModuleId::Dl3074, true);
    let calls = test.world.get().calls.clone();
    assert!(!calls.iter().any(|call| call.contains("engine")));
    let commands = test.commands();
    let on = Command::Set(Switch::PveInbound, true);
    assert_eq!(commands.last(), Some(&on));
    let mine = |command: &Command| command.provider() == ProviderId::Xbox3074;
    assert!(commands.iter().all(mine), "{commands:?}");
    let all = limiter_core::ModuleId::ALL.into_iter();
    let all: Vec<_> = all
        .filter(|module| module.provider() == ProviderId::Xbox3074)
        .collect();
    assert_eq!(enables(&commands), all);

    // It fails again.
    assert!(test.controller.is_on(ModuleId::Dl3074));
    give_up(&mut test, Switch::PveInbound);
    assert!(!test.controller.is_on(ModuleId::Dl3074));
    assert!(test.controller.is_on(ModuleId::Dl27k));
}

#[test]
fn modules_disabled_before_capturing_worked_are_enabled_again() {
    let mut test = Test::new(Settings::default());
    give_up(&mut test, Switch::PveInbound);
    test.commands();
    test.net(ProviderId::Xbox3074, Notice::CaptureStarted);
    let commands = test.commands();
    assert!(enables(&commands).contains(&limiter_core::ModuleId::Pve));
    let turned_on = |command: &Command| matches!(command, Command::Set(_, true));
    assert!(!commands.iter().any(turned_on), "{commands:?}");
    // Once is enough.
    test.net(ProviderId::Xbox3074, Notice::CaptureStarted);
    assert_eq!(test.commands(), []);
}

#[test]
fn turning_on_a_size_filter_tries_a_failed_provider_again() {
    let mut test = Test::new(Settings::default());
    give_up(&mut test, Switch::PvpInbound);
    test.commands();
    let mut settings = Settings::default();
    settings.modules.size_filters.p27k.on = true;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    let commands = test.commands();
    let filter = limiter_core::ModuleId::SizeFilter27k;
    assert!(enables(&commands).contains(&filter));
    assert!(commands.contains(&Command::Set(Switch::SizeFilter27k, true)));
}

#[test]
fn replacing_a_crashed_engine_first_sends_what_the_others_hold() {
    let mut test = Test::new(Settings::default());
    test.set(ModuleId::Dl27k, true);
    let crashed = Notice::Error(NetError::WorkerCrashed);
    test.net(ProviderId::Xbox3074, crashed);
    assert!(test.controller.is_on(ModuleId::Dl27k));
    test.forget();
    test.world.get().fail.push("send");
    test.set(ModuleId::Dl3074, true);
    let calls = test.calls();
    let at = |name: &str| calls.iter().position(|call| call == name);
    let untick = at("send Set(PvpInbound, false)");
    assert!(untick.is_some() && untick < at("stop engine"), "{calls:?}");
    assert!(at("stop engine") < at("start engine"));
    assert!(!test.controller.is_on(ModuleId::Dl27k));
}

#[test]
fn every_refused_start_tells_the_user() {
    let mut test = Test::new(swap_settings());
    test.focus(false);
    for tries in 1..=2 {
        test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
        assert!(!test.controller.macros.running(MacroId::Swap));
        assert_eq!(test.snapshot().notifications.len(), tries);
    }
}

/// Puts the controller in a busy state: the game is frozen by the pauser, a
/// swap holds input in the middle of its run or only Load Manipulation is
/// running, and several blocks are on. Returns the switches that were on.
fn busy(test: &mut Test, with: MacroId) -> Vec<Switch> {
    if with == MacroId::Swap {
        test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
        test.wait(Duration::from_millis(1500));
        while test.world.get().held.is_empty() {
            test.wait(Duration::from_millis(10));
        }
    }
    for module in [
        ModuleId::Dl3074,
        ModuleId::Dl27k,
        ModuleId::Block30k,
        ModuleId::Block7500,
        ModuleId::LoadManipulation,
        ModuleId::SlowUl3074,
    ] {
        test.set(module, true);
    }
    if with != MacroId::Swap {
        // The swap holds it itself.
        test.set(ModuleId::Ul3074, true);
    }
    test.set(ModuleId::GamePause, true);

    assert!(test.controller.macros.running(with));
    assert!(test.controller.is_on(ModuleId::GamePause));
    assert!(test.world.get().frozen);
    assert_eq!(test.world.get().held.is_empty(), with != MacroId::Swap);

    let on: Vec<Switch> = test
        .controller
        .switches
        .iter()
        .filter(|(_, state)| state.since.is_some())
        .map(|(switch, _)| *switch)
        .collect();
    for expected in [
        Switch::PveOutbound,
        Switch::PveInbound,
        Switch::PvpInbound,
        Switch::Instance,
        Switch::Api,
        Switch::LoadHold,
        Switch::PveSlowOutbound,
    ] {
        assert!(on.contains(&expected), "{expected:?} is not on: {on:?}");
    }
    on
}

/// Checks the fake world after shutdown: the game is resumed, no input is
/// held, the engine is stopped, settings were saved and every switch that
/// was on got turned off.
fn assert_put_back(test: &Test, on: &[Switch], extra_off: &[Switch]) {
    let state = test.world.get();
    let calls = state.calls.clone();
    let commands = state.commands.clone();
    assert!(!state.frozen, "the game is still frozen");
    assert!(
        state.held.is_empty(),
        "input is still held: {:?}",
        state.held
    );
    assert!(state.saved.is_some(), "settings were not saved");
    drop(state);
    for switch in on.iter().chain(extra_off) {
        assert!(
            commands.contains(&Command::Set(*switch, false)),
            "{switch:?} was not turned off: {commands:?}"
        );
    }
    for step in ["resume", "release all", "stop engine", "save"] {
        assert!(
            calls.iter().any(|call| call == step),
            "{step} was not done: {calls:?}"
        );
    }
    let at = |name: &str| calls.iter().position(|call| call == name);
    assert!(at("resume") < at("stop engine"), "{calls:?}");
    assert!(at("release all") < at("stop engine"), "{calls:?}");
    assert!(at("stop engine") < at("save"), "{calls:?}");
}

#[test]
fn shutdown_with_pauser_swap_and_blocks_on_puts_everything_back() {
    for with in [MacroId::Swap, MacroId::Load] {
        let mut test = Test::new(swap_settings());
        let on = busy(&mut test, with);
        test.forget();
        test.controller.shutdown(test.now);

        assert_put_back(&test, &on, &[]);
        assert!(test.controller.queue.is_empty());
        assert!(test.controller.frozen_by.is_empty());
        assert!(!test.controller.engine.running);
        for id in MacroId::ALL {
            assert!(
                !test.controller.macros.running(id),
                "{id:?} is still running"
            );
        }
        assert!(!test.controller.is_on(ModuleId::GamePause));
        assert!(!test.controller.is_on(ModuleId::LoadManipulation));
    }
}

#[test]
fn quitting_and_a_panic_during_shutdown_while_busy_puts_everything_back() {
    for with in [MacroId::Swap, MacroId::Load] {
        for panic in [None, Some("stop scripts"), Some("resume"), Some("save")] {
            let mut test = Test::new(swap_settings());
            let on = busy(&mut test, with);
            if let Some(step) = panic {
                test.world.get().panic.push(step);
            }
            test.forget();
            let Test {
                controller,
                world,
                shared,
                now: _,
            } = test;
            let (sender, messages) = crossbeam_channel::unbounded();
            sender.send(Message::Quit).unwrap();
            assert!(run(controller, &messages, never()), "{panic:?}");

            let state = world.get();
            let calls = state.calls.clone();
            let commands = state.commands.clone();
            let held = state.held.clone();
            let frozen = state.frozen;
            let saved = state.saved.is_some();
            drop(state);
            for switch in &on {
                assert!(
                    commands.contains(&Command::Set(*switch, false)),
                    "{panic:?}: {switch:?} was not turned off: {commands:?}"
                );
            }
            for step in ["stop engine", "save"] {
                assert!(
                    calls.iter().any(|call| call == step),
                    "{panic:?}: {step} was not done: {calls:?}"
                );
            }
            // A panic in one step does not stop the steps after it from undoing
            // what they can. Only "resume" and "save" themselves are allowed to
            // leave their own effect undone.
            if panic != Some("resume") {
                assert!(!frozen, "{panic:?}: the game is still frozen");
            }
            assert!(held.is_empty(), "{panic:?}: input is still held: {held:?}");
            if panic != Some("save") {
                assert!(saved, "{panic:?}: settings were not saved");
            }
            assert_eq!(shared.take_events(), [AppEvent::Quit], "{panic:?}");
        }
    }
}

#[test]
fn a_panic_while_busy_still_puts_everything_back() {
    for with in [MacroId::Swap, MacroId::Load] {
        let mut test = Test::new(swap_settings());
        let on = busy(&mut test, with);
        test.world.get().panic.push("play sound");
        test.forget();
        let Test {
            controller,
            world,
            shared,
            now: _,
        } = test;
        let (sender, messages) = crossbeam_channel::unbounded();
        let command = UiCommand::SetModule {
            module: ModuleId::Ul27k,
            on: true,
        };
        sender.send(Message::Ui(command)).unwrap();
        assert!(!run(controller, &messages, never()));

        let state = world.get();
        let calls = state.calls.clone();
        let commands = state.commands.clone();
        let held = state.held.clone();
        let frozen = state.frozen;
        let saved = state.saved.is_some();
        drop(state);
        // The switch that was being ticked when the panic happened is turned off
        // too.
        for switch in on.iter().chain(&[Switch::PvpOutbound]) {
            assert!(
                commands.contains(&Command::Set(*switch, false)),
                "{switch:?} was not turned off: {commands:?}"
            );
        }
        for step in ["resume", "release all", "stop engine", "save"] {
            assert!(
                calls.iter().any(|call| call == step),
                "{step} was not done: {calls:?}"
            );
        }
        assert!(!frozen, "the game is still frozen");
        assert!(held.is_empty(), "input is still held: {held:?}");
        assert!(saved, "settings were not saved");
        assert_eq!(shared.take_events(), [AppEvent::Quit]);
    }
}

// ---- Macros that press keys ----

/// Red, green and blue for this many pixels, with enough detail for an icon.
fn pattern(pixels: i32) -> Vec<u8> {
    let bytes = (0..pixels * 3).map(|i| u8::try_from(i / 7 * 37 % 251).unwrap());
    bytes.collect()
}

fn icons() -> Vec<GunPicture> {
    vec![picture(); limiter_bungie::GUN_LOOKS.len()]
}

fn picture() -> GunPicture {
    let side = i32::try_from(GUN_PICTURE_SIZE).unwrap();
    GunPicture::new(&pattern(side * side)).unwrap()
}

/// Everything GroundSkate, Wish Wall and 75 Damage need, with F6 as the bind of
/// each, and a swap that takes a minute.
fn ready_settings() -> Settings {
    let mut settings = swap_settings();
    settings.swaps.skip = settings.swaps.profiles[0].clone();
    settings.modules.wish_wall.wish = 7;
    settings.modules.wish_wall.sensitivity = 6;
    settings.modules.ground_skate.swap_to_sword = true;
    for module in [ModuleId::WishWall, ModuleId::Damage75] {
        settings.set_chord(bind(module), Chord::new(["F6"]));
    }
    settings
}

fn prepare(fake: &mut Fake) {
    let keys = [
        (GameKey::Jump, "Space"),
        (GameKey::LightAttack, "MouseLeft"),
        (GameKey::AirDive, "X"),
        (GameKey::Kinetic, "Key1"),
        (GameKey::Power, "Key3"),
    ];
    let keys = keys.map(|(key, name)| (key, FoundKey::Key(name.into())));
    fake.keys.keys = keys.into();
    fake.guns = Gun::ALL.map(|gun| (gun, picture())).into();
    fake.icons = Some(icons());
}

fn ready() -> Test {
    Test::with(ready_settings(), true, prepare)
}

const ALONE: [(MacroId, ModuleId, &str); 4] = [
    (MacroId::Dialogue, ModuleId::DialogueSkip, "Dialogue Skip"),
    (MacroId::GroundSkate, ModuleId::GroundSkate, "GroundSkate"),
    (MacroId::WishWall, ModuleId::WishWall, "Wish Wall"),
    (MacroId::Damage75, ModuleId::Damage75, "75 Damage"),
];

#[test]
fn only_one_macro_that_presses_keys_runs() {
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    for (first, module, name) in ALONE {
        let mut test = ready();
        test.fire(bind(module));
        assert!(test.running(first), "{first:?}");
        for (other, module, other_name) in ALONE {
            if other != first {
                test.fire(bind(module));
                assert!(!test.running(other), "{other:?} during {first:?}");
                let text = format!("{other_name} not started: {name} is running");
                assert_eq!(test.last_note(), text);
            }
        }
        test.fire(swap);
        assert!(!test.running(MacroId::Swap), "during {first:?}");
        assert!(test.running(first), "{first:?} was disturbed");
    }
    let mut test = ready();
    test.fire(swap);
    for (other, module, name) in ALONE {
        test.fire(bind(module));
        assert!(!test.running(other), "{other:?} during a swap");
        let text = format!("{name} not started: a loadout swap is running");
        assert_eq!(test.last_note(), text);
    }
    assert!(test.running(MacroId::Swap));
}

#[test]
fn a_second_swap_is_refused_with_a_message() {
    let swap = |number| KeyTarget::Swap(SwapProfileId::Numbered(number));
    let mut test = ready();
    test.fire(swap(0));
    for other in [swap(1), KeyTarget::Swap(SwapProfileId::Skip)] {
        let before = test.snapshot().notifications.len();
        test.fire(other);
        assert_eq!(test.snapshot().notifications.len(), before + 1);
        let text = "Loadout swap not started: another one is running";
        assert_eq!(test.last_note(), text);
        let profile = SwapProfileId::Numbered(0);
        assert_eq!(test.snapshot().swap.map(|s| s.profile), Some(profile));
    }
    // Its own bind still stops it, without a message.
    let before = test.snapshot().notifications.len();
    test.fire(swap(0));
    assert!(!test.running(MacroId::Swap));
    assert_eq!(test.snapshot().notifications.len(), before);
}

#[test]
fn dialogue_skip_does_not_start_by_itself_during_another_macro() {
    let mut settings = ready_settings();
    settings.modules.dialogue_skip.enabled = true;
    let remote = ([1, 2, 3, 4], 30_000).into();
    let new = || EngineEvent::NewInstance { remote };
    let mut test = Test::with(settings, true, prepare);
    test.engine(ProviderId::Tcp30k, new());
    assert!(test.running(MacroId::Dialogue));
    test.set(ModuleId::DialogueSkip, false);
    test.fire(bind(ModuleId::WishWall));
    test.engine(ProviderId::Tcp30k, new());
    assert!(!test.running(MacroId::Dialogue));
    assert!(test.running(MacroId::WishWall));
    let notes = test.snapshot().notifications.clone();
    let text = "Dialogue Skip not started: Wish Wall is running";
    assert_eq!(notes.iter().filter(|note| note.text == text).count(), 1);

    // Nobody asked for it here.
    let mut test = ready();
    test.fire(bind(ModuleId::WishWall));
    let before = test.snapshot().notifications.len();
    test.engine(ProviderId::Tcp30k, new());
    assert_eq!(test.snapshot().notifications.len(), before);
}

#[test]
fn ground_skate_presses_destinys_keys() {
    let mut test = ready();
    test.fire(bind(ModuleId::GroundSkate));
    test.fire(bind(ModuleId::GroundSkate));
    test.wait(Duration::from_secs(1));
    let presses = |calls: Vec<String>| {
        let presses = calls.into_iter().filter(|call| call.starts_with("press"));
        presses.collect::<Vec<_>>()
    };
    let expected = [
        "press Key(51)",
        "press Key(32)",
        "press Mouse(Left)",
        "press Key(32)",
        "press Key(88)",
    ];
    assert_eq!(presses(test.calls()), expected);
    assert!(test.world.get().held.is_empty());
    assert!(!test.running(MacroId::GroundSkate));

    // A key the user holds is left alone, down and up.
    test.world.get().user_holds.push("Space".into());
    test.fire(bind(ModuleId::GroundSkate));
    test.wait(Duration::from_secs(1));
    let calls = test.calls();
    assert!(!calls.iter().any(|c| c.contains("Key(32)")), "{calls:?}");
    assert!(calls.iter().any(|c| c == "release Key(88)"), "{calls:?}");
}

#[test]
fn changed_keys_count_at_once_and_unusable_ones_are_explained() {
    let mut test = ready();
    let wheel = FoundKey::Unusable("mouse wheel up".into());
    test.world.get().keys.keys.insert(GameKey::Jump, wheel);
    test.fire(bind(ModuleId::GroundSkate));
    assert!(!test.running(MacroId::GroundSkate));
    let error = test.snapshot().errors[0].message.clone();
    assert!(error.contains("\"Jump\" on \"mouse wheel up\""), "{error}");

    let mut settings = ready_settings();
    settings.set_chord(KeyTarget::Game(GameKey::Jump), Chord::new(["J"]));
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    test.fire(bind(ModuleId::GroundSkate));
    assert!(test.running(MacroId::GroundSkate));
    test.wait(Duration::from_secs(1));
    let calls = test.calls();
    assert!(calls.iter().any(|c| c == "press Key(74)"), "{calls:?}");
}

#[test]
fn wish_wall_waits_for_its_key_and_stops_with_it() {
    let mut test = ready();
    test.world.get().user_holds = vec!["F6".into()];
    test.fire(bind(ModuleId::WishWall));
    test.wait(Duration::from_secs(2));
    let turned = |calls: &[String]| calls.iter().any(|call| call.starts_with("turn"));
    assert!(!turned(&test.calls()), "the key is still down");
    test.world.get().user_holds.clear();
    test.wait(Duration::from_secs(1));
    let calls = test.calls();
    assert!(turned(&calls), "{calls:?}");
    assert!(calls.contains(&"press Mouse(Left)".to_owned()), "{calls:?}");
    test.fire(bind(ModuleId::WishWall));
    assert!(!test.running(MacroId::WishWall));
    assert!(!test.world.get().watching);

    // Not in the first 500 ms.
    test.fire(bind(ModuleId::WishWall));
    test.wait(Duration::from_millis(400));
    test.fire(bind(ModuleId::WishWall));
    assert!(test.running(MacroId::WishWall));
    let event = HotkeyEvent::Input {
        key: Key::from_name("Escape").unwrap(),
        down: true,
        cursor: (0, 0),
    };
    test.controller.hotkey(event, test.now);
    assert!(!test.running(MacroId::WishWall));
}

#[test]
fn wish_wall_needs_its_settings_and_a_game_that_runs() {
    for (wish, sensitivity) in [(0, 6), (7, 0)] {
        let mut settings = ready_settings();
        settings.modules.wish_wall.wish = wish;
        settings.modules.wish_wall.sensitivity = sensitivity;
        let mut test = Test::with(settings, true, prepare);
        test.fire(bind(ModuleId::WishWall));
        assert!(!test.running(MacroId::WishWall));
        assert_eq!(test.snapshot().errors.len(), 1);
    }
    let mut test = ready();
    test.set(ModuleId::GamePause, true);
    test.fire(bind(ModuleId::WishWall));
    assert!(!test.running(MacroId::WishWall));
    assert_eq!(test.last_note(), "Wish Wall not started: Game Pause is on");
    test.set(ModuleId::GamePause, false);
    test.fire(bind(ModuleId::WishWall));
    assert!(test.running(MacroId::WishWall));
    test.set(ModuleId::GamePause, true);
    assert!(!test.running(MacroId::WishWall));
}

#[test]
fn wish_wall_steps_on_the_plate_only_if_the_mouse_was_left_alone() {
    for (travel, steps) in [(40, true), (41, false)] {
        let mut settings = ready_settings();
        settings.modules.wish_wall.step_on_plate = true;
        let mut test = Test::with(settings, true, prepare);
        test.tap(ModuleId::WishWall);
        test.wait(Duration::from_secs(1));
        assert!(test.world.get().watching);
        test.world.get().travel = travel;
        test.wait(Duration::from_secs(30));
        assert!(!test.running(MacroId::WishWall));
        let back = test.calls().contains(&"press Key(83)".to_owned());
        assert_eq!(back, steps, "{travel}");
        assert!(!test.world.get().watching);
    }
}

/// Runs 75 Damage until 7500 is on.
fn damage_75_holds(test: &mut Test) {
    test.tap(ModuleId::Damage75);
    for _ in 0..3000 {
        if test.controller.is_on(ModuleId::Block7500) {
            return;
        }
        test.wait(Duration::from_millis(5));
    }
    panic!("75 Damage never held 7500: {:?}", test.calls());
}

#[test]
fn damage_75_gets_its_pictures_when_it_is_first_started() {
    let asked = |test: &Test| test.world.get().icon_requests;
    // Without any of the user's own pictures, or with only one of them.
    for own in [&[][..], &[Gun::Duality], &[Gun::Lorentz]] {
        let mut test = Test::with(ready_settings(), true, |fake| {
            prepare(fake);
            fake.icons = None;
            fake.guns.retain(|gun, _| own.contains(gun));
        });
        assert_eq!(test.snapshot().gun_icons, GunIcons::Missing);
        assert_eq!(asked(&test), 0, "not before they are needed");
        test.forget();
        for _ in 0..3 {
            test.fire(bind(ModuleId::Damage75));
            test.wait(Duration::from_millis(100));
        }
        assert!(!test.running(MacroId::Damage75));
        assert_eq!(test.commands(), [], "7500 is not touched");
        let text = "75 Damage is getting pictures of its guns. Try again in a moment";
        assert_eq!(test.last_note(), text);
        assert_eq!(test.snapshot().gun_icons, GunIcons::Loading);
        test.ui(UiCommand::LoadGunIcons);
        assert_eq!(asked(&test), 1);

        // It says what is wrong, and only a start asks again.
        let answer = Message::GunIcons(Err("nobody answered".into()));
        test.controller.message(answer, test.now);
        let error = test.snapshot().errors[0].message.clone();
        assert!(error.contains("nobody answered"), "{error}");
        assert_eq!(test.snapshot().gun_icons, GunIcons::Failed(error));
        test.ui(UiCommand::LoadGunIcons);
        assert_eq!(asked(&test), 1);
        test.fire(bind(ModuleId::Damage75));
        assert_eq!(asked(&test), 2);

        let answer = Message::GunIcons(Ok(icons()));
        test.controller.message(answer, test.now);
        assert_eq!(test.snapshot().gun_icons, GunIcons::Ready);
        assert_eq!(test.world.get().icons, Some(icons()));
        test.wait(Duration::from_millis(100));
        test.fire(bind(ModuleId::Damage75));
        assert!(test.running(MacroId::Damage75));
        test.ui(UiCommand::LoadGunIcons);
        assert_eq!(asked(&test), 2, "never again");
    }

    // The user's own pictures are enough, and those that cannot be saved too.
    let mut test = Test::with(ready_settings(), true, |fake| {
        prepare(fake);
        fake.icons = None;
        fake.fail.push("save gun icons");
    });
    test.ui(UiCommand::LoadGunIcons);
    test.controller
        .message(Message::GunIcons(Ok(icons())), test.now);
    assert_eq!(test.snapshot().gun_icons, GunIcons::Ready);
    assert_eq!(test.snapshot().errors.len(), 1);
    let mut test = Test::with(ready_settings(), true, |fake| {
        prepare(fake);
        fake.icons = None;
    });
    test.fire(bind(ModuleId::Damage75));
    assert!(test.running(MacroId::Damage75));
    assert_eq!(asked(&test), 1);
}

#[test]
fn damage_75_swaps_between_the_guns() {
    let mut test = ready();
    damage_75_holds(&mut test);
    test.wait(Duration::from_secs(20));
    assert!(test.running(MacroId::Damage75));
    let commands = test.commands();
    for command in [
        Command::Set(Switch::PveOutbound, true),
        Command::Set(Switch::Api, false),
        Command::Set(Switch::PveOutbound, false),
        Command::Set(Switch::Api, true),
    ] {
        assert!(commands.contains(&command), "{command:?}: {commands:?}");
    }
    test.fire(bind(ModuleId::Damage75));
    test.wait(Duration::from_secs(1));
    assert!(!test.running(MacroId::Damage75));
    assert!(test.world.get().held.is_empty());
    assert!(!test.world.get().inventory.open);
    for module in [ModuleId::Block7500, ModuleId::Ul3074] {
        assert!(!test.controller.is_on(module), "{module:?}");
    }
}

/// Nothing of it is left on or held.
fn assert_damage_75_is_over(test: &Test) {
    assert!(!test.running(MacroId::Damage75));
    for module in [ModuleId::Block7500, ModuleId::Ul3074] {
        assert!(!test.controller.is_on(module), "{module:?}");
    }
    let state = test.world.get();
    assert!(state.held.is_empty(), "{:?}", state.held);
    assert!(!state.inventory.open);
}

/// Runs until the macro ends by itself, and returns what it says then.
fn end_of_damage_75(test: &mut Test, within: Duration) -> String {
    let end = test.now + within;
    while test.running(MacroId::Damage75) {
        assert!(test.now < end, "it goes on");
        test.wait(Duration::from_millis(100));
    }
    // Long enough to read it in the game, and in Limiter until it is dismissed.
    test.wait(Duration::from_secs(10));
    let text = test.controller.macros.damage_75.status().text;
    assert_eq!(test.last_note(), text);
    let errors = test.snapshot().errors.clone();
    assert_eq!(errors.last().map(|error| &error.message), Some(&text));
    text
}

#[test]
fn damage_75_does_not_wait_for_a_left_button_that_the_user_holds() {
    // It is pressed while the macro runs, or was held before that.
    for before in [false, true] {
        let mut test = ready();
        let hold = |test: &Test| test.world.get().user_holds = vec!["MouseLeft".into()];
        if before {
            hold(&test);
        }
        test.fire(bind(ModuleId::Damage75));
        test.wait(KEY_GAP);
        if !before {
            hold(&test);
            let event = HotkeyEvent::Input {
                key: Key::from_name("MouseLeft").unwrap(),
                down: true,
                cursor: (0, 0),
            };
            test.controller.hotkey(event, test.now);
        }
        test.wait(Duration::from_millis(1500));
        let click = "press Mouse(Left)".to_owned();
        assert!(test.calls().contains(&click), "held before: {before}");
        // Also through a shot, for which it leaves the button to the user.
        test.wait(Duration::from_secs(5));
        assert!(test.running(MacroId::Damage75));
        test.fire(bind(ModuleId::Damage75));
        test.wait(Duration::from_secs(1));
        assert_damage_75_is_over(&test);
    }
}

#[test]
fn damage_75_stops_at_the_first_step_that_fails_and_says_what_to_do() {
    let mut test = ready();
    test.world.get().no_guns = true;
    test.tap(ModuleId::Damage75);
    let text = end_of_damage_75(&mut test, Duration::from_secs(5));
    for part in [
        "no Duality or Lorentz Driver in the energy slot",
        "best match",
        "Equip Duality or Lorentz Driver first",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let calls = test.calls();
    let clicked = calls.iter().any(|call| call.starts_with("press Mouse"));
    assert!(!clicked, "{calls:?}");
    assert_damage_75_is_over(&test);
}

#[test]
fn later_rounds_of_damage_75_look_at_nothing_and_a_stop_lets_go_of_both_ports() {
    // Also if clicks are lost, which it cannot notice.
    for lost in [false, true] {
        let mut test = ready();
        damage_75_holds(&mut test);
        test.wait(Duration::from_secs(10));
        test.world.get().no_swap = lost;
        test.forget();
        test.wait(Duration::from_secs(20));
        let calls = test.calls();
        let count = |what: &str| calls.iter().filter(|c| c.starts_with(what)).count();
        assert_eq!(count("image"), 0, "{calls:?}");
        assert!(count("press Mouse(Left)") >= 8, "{calls:?}");

        let both = |test: &Test| {
            let modules = [ModuleId::Block7500, ModuleId::Ul3074];
            modules.iter().all(|id| test.controller.is_on(*id))
        };
        let end = test.now + Duration::from_secs(10);
        while !both(&test) {
            assert!(test.now < end, "never holds both");
            test.wait(Duration::from_millis(5));
        }
        test.forget();
        test.fire(bind(ModuleId::Damage75));
        let commands = test.commands();
        for switch in [Switch::Api, Switch::PveOutbound] {
            assert!(commands.contains(&Command::Set(switch, false)));
        }
        test.wait(Duration::from_secs(1));
        assert_damage_75_is_over(&test);
    }
}

#[test]
fn damage_75_lets_go_if_a_port_cannot_be_held() {
    let mut test = ready();
    damage_75_holds(&mut test);
    test.forget();
    test.world.get().fail.push("send");
    test.wait(Duration::from_secs(5));
    assert!(!test.running(MacroId::Damage75));
    // It was still told to let go of 7500.
    let off = Command::Set(Switch::Api, false);
    assert!(test.commands().contains(&off));
    for module in [ModuleId::Block7500, ModuleId::Ul3074] {
        assert!(!test.controller.is_on(module), "{module:?}");
    }
    assert!(test.world.get().held.is_empty());
    let errors = test.snapshot().errors.clone();
    assert!(errors.iter().any(|e| e.message == "send failed."));
}

/// The tick is the first thing it does.
#[test]
fn damage_75_does_nothing_in_the_game_if_7500_cannot_be_ticked() {
    let mut test = ready();
    test.world.get().fail.push("send");
    test.tap(ModuleId::Damage75);
    test.wait(Duration::from_secs(5));
    let calls = test.calls();
    let tick = format!("send {:?}", Command::Set(Switch::Api, true));
    assert!(calls.contains(&tick), "{calls:?}");
    let input = |call: &String| call.starts_with("press") || call.starts_with("move");
    assert!(!calls.iter().any(input), "{calls:?}");
    let errors = test.snapshot().errors.clone();
    assert!(errors.iter().any(|e| e.message == "send failed."));
    assert_damage_75_is_over(&test);
}

#[test]
fn saved_pictures_of_the_guns_are_used_without_asking_again() {
    let start = |icons| {
        Test::with(ready_settings(), true, |fake| {
            prepare(fake);
            fake.icons = icons;
            // Only Bungie's.
            fake.guns.clear();
        })
    };
    let mut test = start(Some(icons()));
    assert_eq!(test.snapshot().gun_icons, GunIcons::Ready);
    test.ui(UiCommand::LoadGunIcons);
    test.fire(bind(ModuleId::Damage75));
    assert!(test.running(MacroId::Damage75));
    assert_eq!(test.world.get().icon_requests, 0);

    // To get them, no key is needed, and nothing else is asked.
    let mut test = start(None);
    assert!(!test.snapshot().bungie_key);
    test.ui(UiCommand::LoadGunIcons);
    assert_eq!(test.world.get().icon_requests, 1);
    assert_eq!(test.world.get().bungie, []);
}

#[test]
fn pictures_that_come_while_75_damage_runs_do_not_disturb_it() {
    for answer in [Ok(icons()), Err("nobody answered".to_owned())] {
        let came = answer.is_ok();
        // It starts with the user's own.
        let mut test = Test::with(ready_settings(), true, |fake| {
            prepare(fake);
            fake.icons = None;
        });
        damage_75_holds(&mut test);
        test.controller.message(Message::GunIcons(answer), test.now);
        assert!(test.running(MacroId::Damage75));
        assert!(test.controller.is_on(ModuleId::Block7500));
        test.wait(Duration::from_secs(10));
        assert!(test.running(MacroId::Damage75));
        test.fire(bind(ModuleId::Damage75));
        test.wait(Duration::from_secs(1));
        assert!(!test.running(MacroId::Damage75));

        // From now on they are enough.
        for gun in Gun::ALL {
            test.ui(UiCommand::ClearGunPicture(gun));
        }
        test.fire(bind(ModuleId::Damage75));
        assert_eq!(test.running(MacroId::Damage75), came);
    }
}

/// Every way a swap can fail to see the loadout page.
#[test]
fn a_swap_that_sees_no_page_clicks_nothing_and_lets_go() {
    type Trouble = (&'static str, fn(&mut Fake));
    let troubles: [Trouble; 3] = [
        ("no page", |fake| fake.no_loadouts = true),
        ("no picture", |fake| fake.fail.push("image")),
        ("no window", |fake| fake.game.window = None),
    ];
    let mut settings = ready_settings();
    settings.swaps.profiles[0].port_3074 = true;
    settings.swaps.found_slots = Some(old_slots());
    settings.swaps.profiles[1] = settings.swaps.profiles[0].clone();
    settings.swaps.profiles[1].port_3074 = false;
    let without_ports = KeyTarget::Swap(SwapProfileId::Numbered(1));
    let profile = KeyTarget::Swap(SwapProfileId::Numbered(0));
    for (name, trouble) in troubles {
        for target in [profile, without_ports] {
            let what = format!("{name}, {target:?}");
            let mut test = Test::with(settings.clone(), true, |fake| {
                prepare(fake);
                trouble(fake);
            });
            test.fire(target);
            assert!(test.running(MacroId::Swap), "{what}");
            test.wait(Duration::from_secs(8));
            assert!(!test.running(MacroId::Swap), "{what}");
            let commands = test.world.get().commands.clone();
            let held = commands.contains(&Command::Set(Switch::PveOutbound, true));
            assert_eq!(held, target == profile, "{what}");
            assert_eq!(left_on(Vec::new(), &commands), [], "{what}");
            let calls = test.calls();
            let mouse = |c: &String| c.starts_with("move") || c.contains("Mouse(");
            assert!(!calls.iter().any(mouse), "{what}: {calls:?}");
            assert!(test.world.get().held.is_empty(), "{what}");
            let result = test.snapshot().swap_result.clone().unwrap();
            assert!(!result.good, "{what}");
            assert_eq!(test.last_note(), result.text, "{what}");
            let seen = result.text.contains("Best match");
            assert_eq!(seen, name == "no page", "{what}: {result:?}");
            assert_eq!(found_slots(test.shared.take_events()), [], "{what}");
        }
    }
}

#[test]
fn a_swap_stopped_at_any_moment_lets_go() {
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    type Stop<'a> = (&'a str, &'a dyn Fn(&mut Test));
    let stops: [Stop<'_>; 4] = [
        ("bind", &|test| test.fire(swap)),
        ("title bar", &|test| test.ui(UiCommand::StopSwap)),
        ("focus", &|test| test.focus(false)),
        ("shutdown", &|test| test.controller.shutdown(test.now)),
    ];
    let mut settings = ready_settings();
    settings.swaps.profiles[0].port_3074 = true;
    // While the menu opens, during a second press of the key, and between clicks.
    for no_loadouts in [false, true] {
        for time in [0, 10, 40, 100, 300, 700, 1500, 1990, 2005, 2500] {
            for (name, stop) in stops {
                let what = format!("{name} after {time} ms, no page: {no_loadouts}");
                let mut test = Test::with(settings.clone(), true, prepare);
                test.world.get().no_loadouts = no_loadouts;
                test.fire(swap);
                test.wait(Duration::from_millis(time));
                assert!(test.running(MacroId::Swap), "{what}");
                assert!(test.controller.is_on(ModuleId::Ul3074), "{what}");
                stop(&mut test);
                assert!(!test.running(MacroId::Swap), "{what}");
                if name != "shutdown" {
                    // Answers that were on their way start nothing again.
                    test.wait(Duration::from_secs(1));
                }
                let fake = test.world.get();
                assert!(fake.held.is_empty(), "{what}: {:?}", fake.held);
                assert_eq!(left_on(Vec::new(), &fake.commands), [], "{what}");
            }
        }
    }
}

#[test]
fn a_swap_without_a_loadout_page_says_why_and_lets_go_of_the_ports() {
    let mut settings = ready_settings();
    settings.swaps.profiles[0].port_3074 = true;
    let mut test = Test::with(settings, true, prepare);
    test.world.get().no_loadouts = true;
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    test.wait(Duration::from_secs(6));
    assert!(!test.running(MacroId::Swap));
    let text = test.controller.macros.swap.status().text;
    for part in ["before the first click", "did not open", "Best match"] {
        assert!(text.contains(part), "{text}");
    }
    assert_eq!(test.last_note(), text);
    let result = test.snapshot().swap_result.clone().unwrap();
    assert_eq!((result.text, result.good), (text, false));
    let commands = test.commands();
    let ul = |on| Command::Set(Switch::PveOutbound, on);
    assert_eq!(commands.last(), Some(&ul(false)), "{commands:?}");
    assert!(commands.contains(&ul(true)));
    assert!(!test.controller.is_on(ModuleId::Ul3074));
    assert!(test.world.get().held.is_empty());
}

#[test]
fn new_macros_stop_and_let_go_when_destiny_is_left() {
    for (id, module, _) in ALONE {
        let mut test = ready();
        test.tap(module);
        test.wait(Duration::from_millis(300));
        assert!(test.running(id), "{id:?}");
        test.focus(false);
        test.wait(Duration::from_secs(1));
        assert!(!test.running(id), "{id:?}");
        assert!(test.world.get().held.is_empty(), "{id:?}");
    }
    let mut test = ready();
    damage_75_holds(&mut test);
    test.focus(false);
    assert!(!test.controller.is_on(ModuleId::Block7500));
    assert!(!test.controller.is_on(ModuleId::Ul3074));
}

#[test]
fn shutdown_and_a_crash_during_each_new_macro_put_everything_back() {
    // How long each has run, so that every kind of step is met.
    let times = [0, 20, 150, 400, 900, 1700, 3000, 5000, 7500];
    for (id, module, _) in ALONE {
        for time in times {
            for crash in [false, true] {
                let mut test = ready();
                test.tap(module);
                test.wait(Duration::from_millis(time));
                let on: Vec<Switch> = test
                    .controller
                    .switches
                    .iter()
                    .filter(|(_, state)| state.since.is_some())
                    .map(|(switch, _)| *switch)
                    .collect();
                test.forget();
                let world = test.world.clone();
                if crash {
                    world.get().panic.push("play sound");
                    let (sender, messages) = crossbeam_channel::unbounded();
                    let (module, on) = (ModuleId::Dl27k, true);
                    let command = UiCommand::SetModule { module, on };
                    sender.send(Message::Ui(command)).unwrap();
                    assert!(!run(test.controller, &messages, never()));
                } else {
                    test.controller.shutdown(test.now);
                    assert!(MacroId::ALL.iter().all(|id| !test.running(*id)));
                }
                let state = world.get();
                let what = format!("{id:?} after {time} ms, crash: {crash}");
                assert!(state.held.is_empty(), "{what}: {:?}", state.held);
                assert_eq!(left_on(on, &state.commands), [], "{what}");
                assert!(state.calls.contains(&"release all".to_owned()), "{what}");
                assert!(state.calls.contains(&"stop engine".to_owned()), "{what}");
            }
        }
    }
}

/// The switches that are on after these commands.
fn left_on(on: Vec<Switch>, commands: &[Command]) -> Vec<Switch> {
    let mut on: BTreeSet<Switch> = on.into_iter().collect();
    for command in commands {
        match command {
            Command::Set(switch, true) => {
                on.insert(*switch);
            }
            Command::Set(switch, false) => {
                on.remove(switch);
            }
            _ => {}
        }
    }
    on.into_iter().collect()
}

#[test]
fn a_crash_while_a_new_macro_sends_input_puts_everything_back() {
    for (id, module, _) in ALONE {
        for step in ["press", "move", "turn"] {
            let mut test = ready();
            test.world.get().panic.push(step);
            let run = AssertUnwindSafe(|| {
                test.tap(module);
                test.wait(Duration::from_secs(8));
            });
            let crashed = catch_unwind(run).is_err();
            let used = match step {
                "press" => id != MacroId::Dialogue,
                "move" => id == MacroId::Damage75,
                _ => id == MacroId::WishWall,
            };
            assert_eq!(crashed, used, "{id:?}: {step}");
            test.controller.shutdown(test.now);
            let state = test.world.get();
            assert!(state.held.is_empty(), "{id:?}: {step}");
            assert_eq!(left_on(Vec::new(), &state.commands), [], "{id:?}: {step}");
        }
    }
}

#[test]
fn a_crash_during_a_smooth_release_frees_the_uploads() {
    let mut settings = Settings::default();
    settings.modules.p7500.smooth_release = true;
    let mut test = Test::new(settings);
    test.world.get().user_holds.push("MouseRight".into());
    test.set(ModuleId::Block7500, true);
    test.set(ModuleId::Block7500, false);
    assert!(test.controller.is_on(ModuleId::Ul3074));
    let world = test.world.clone();
    world.get().panic.push("play sound");
    let (sender, messages) = crossbeam_channel::unbounded();
    let (module, on) = (ModuleId::Dl27k, true);
    let command = UiCommand::SetModule { module, on };
    sender.send(Message::Ui(command)).unwrap();
    assert!(!run(test.controller, &messages, never()));
    let state = world.get();
    assert!(state.held.is_empty());
    assert_eq!(left_on(Vec::new(), &state.commands), []);
}

#[test]
fn quick_open_gives_way_to_the_other_input_macros() {
    let mut settings = ready_settings();
    settings.swaps.quick_open.enabled = true;
    let inventory = |test: &mut Test| {
        let event = HotkeyEvent::Input {
            key: Key::from_name("F1").unwrap(),
            down: true,
            cursor: (0, 0),
        };
        test.controller.hotkey(event, test.now);
    };
    let mut test = Test::with(settings.clone(), true, prepare);
    inventory(&mut test);
    assert!(test.running(MacroId::QuickOpen));
    for (id, module, _) in ALONE {
        // It is about to press something.
        let mut test = Test::with(settings.clone(), true, prepare);
        inventory(&mut test);
        test.fire(bind(module));
        assert!(test.running(id));
        assert!(!test.running(MacroId::QuickOpen), "before {id:?}");
        // The user opens the inventory during the other one.
        inventory(&mut test);
        assert!(!test.running(MacroId::QuickOpen), "during {id:?}");
    }
}

/// Runs 75 Damage until the inventory is open, and stops it.
fn stopped_damage_75() -> Test {
    let mut test = ready();
    test.tap(ModuleId::Damage75);
    test.wait(Duration::from_millis(600));
    assert!(test.world.get().inventory.open);
    assert!(test.world.get().held.is_empty());
    test.fire(bind(ModuleId::Damage75));
    assert!(!test.running(MacroId::Damage75));
    assert_eq!(test.world.get().held, [Input::Key(0x70)], "closing it");
    assert!(!test.controller.is_on(ModuleId::Block7500));
    test
}

#[test]
fn damage_75_lets_go_of_the_inventory_key_30_ms_after_its_end() {
    let mut test = stopped_damage_75();
    assert!(test.controller.needs_precision());
    test.wait(Duration::from_millis(29));
    assert_eq!(test.world.get().held.len(), 1);
    test.wait(Duration::from_millis(1));
    assert!(test.world.get().held.is_empty());
    assert!(!test.controller.needs_precision());

    // Another macro or the end of the app does not wait for that.
    let mut test = stopped_damage_75();
    test.fire(bind(ModuleId::WishWall));
    assert!(test.running(MacroId::WishWall));
    assert!(test.world.get().held.is_empty());
    let mut test = stopped_damage_75();
    test.controller.shutdown(test.now);
    assert!(test.world.get().held.is_empty());
}

#[test]
fn late_looks_at_the_screen_are_ignored() {
    // An answer with a copy of the screen, and one of a search in it.
    for searched in [false, true] {
        let mut test = ready();
        test.tap(ModuleId::Damage75);
        let late = loop {
            let end = test.controller.deadline();
            test.now = end.max(test.now);
            test.controller.tick(test.now);
            let answers = std::mem::take(&mut test.world.get().answers);
            let Some((owner, event)) = answers.into_iter().next() else {
                continue;
            };
            if matches!(event, Event::GunsSeen { .. }) == searched {
                break (owner, event);
            }
            test.controller
                .message(Message::Sample(owner, event), test.now);
        };
        let deliver = |test: &mut Test| {
            let message = Message::Sample(late.0, late.1.clone());
            test.controller.message(message, test.now);
        };
        test.wait(Duration::from_millis(500));
        test.fire(bind(ModuleId::Damage75));
        test.wait(Duration::from_secs(1));
        assert!(!test.running(MacroId::Damage75));
        test.world.get().answers.clear();
        test.calls();
        deliver(&mut test);
        assert_eq!(test.calls(), [] as [&str; 0], "after the end");

        test.tap(ModuleId::Damage75);
        test.wait(Duration::from_millis(35));
        assert!(test.running(MacroId::Damage75));
        test.world.get().answers.clear();
        test.calls();
        deliver(&mut test);
        assert_eq!(test.calls(), [] as [&str; 0], "in the next run");
        assert!(test.world.get().answers.is_empty(), "no search either");
    }
}

// ---- 7500 ----

#[test]
fn macros_never_untick_7500_through_the_smooth_release() {
    let start = || {
        let mut settings = ready_settings();
        settings.modules.p7500.smooth_release = true;
        let test = Test::with(settings, true, prepare);
        test.world.get().user_holds.push("MouseRight".into());
        test
    };
    // Until 7500 is off again.
    let watch = |test: &mut Test| {
        assert!(test.controller.is_on(ModuleId::Block7500));
        for _ in 0..8000 {
            test.wait(Duration::from_millis(5));
            assert!(!test.running(MacroId::SmoothRelease));
            if !test.controller.is_on(ModuleId::Block7500) {
                return;
            }
        }
        panic!("7500 stayed on");
    };
    let mut test = start();
    damage_75_holds(&mut test);
    // The helper lets go of everything, and 7500 is only ticked now.
    test.world.get().user_holds = vec!["MouseRight".into()];
    watch(&mut test);
    // It was the shot that let go, not an early end.
    assert!(test.running(MacroId::Damage75));
    assert!(test.controller.is_on(ModuleId::Ul3074));
}

/// 75 Damage goes on with what the user has ticked, and lets go of it at its shots and
/// its end.
#[test]
fn damage_75_takes_over_a_ticked_7500_without_a_smooth_release() {
    let mut settings = ready_settings();
    settings.modules.p7500.smooth_release = true;
    let ticked = || {
        let mut test = Test::with(settings.clone(), true, prepare);
        test.world.get().user_holds = vec!["F6".into(), "MouseRight".into()];
        test.set(ModuleId::Block7500, true);
        test.commands();
        test
    };
    let start = |test: &mut Test, by_key| {
        if by_key {
            test.fire(bind(ModuleId::Damage75));
        } else {
            test.set(ModuleId::Damage75, true);
        }
        test.world.get().user_holds = vec!["MouseRight".into()];
    };
    for by_key in [true, false] {
        // The user would release it smoothly here. A start ends that.
        let mut test = ticked();
        test.set(ModuleId::Block7500, false);
        assert!(test.running(MacroId::SmoothRelease));
        start(&mut test, by_key);
        assert!(!test.running(MacroId::SmoothRelease));
        assert!(!test.controller.is_on(ModuleId::Ul3074));
        assert!(test.running(MacroId::Damage75));

        let mut test = ticked();
        start(&mut test, by_key);
        assert_eq!(test.commands(), [], "it is held already, by key: {by_key}");
        assert!(test.controller.is_on(ModuleId::Block7500));
        for _ in 0..2000 {
            test.wait(Duration::from_millis(5));
            assert!(!test.running(MacroId::SmoothRelease));
            assert!(test.running(MacroId::Damage75));
        }
        // Off and on in turn, once for each round.
        let sent = test.commands().into_iter();
        let sent: Vec<bool> = sent
            .filter_map(|command| match command {
                Command::Set(Switch::Api, on) => Some(on),
                _ => None,
            })
            .collect();
        assert!((3..=8).contains(&sent.len()), "{sent:?}");
        assert!(!sent[0] && sent.windows(2).all(|two| two[0] != two[1]));

        // It may not stay on because it was the user who ticked it.
        test.set(ModuleId::Damage75, false);
        assert!(!test.running(MacroId::SmoothRelease));
        test.wait(Duration::from_secs(1));
        assert_damage_75_is_over(&test);
    }
}

#[test]
fn every_way_of_unticking_7500_can_release_it_smoothly() {
    let set = Command::Set;
    let hold = [set(Switch::PveOutbound, true), set(Switch::Api, false)];
    for by_key in [true, false] {
        for (smooth, aiming) in [(true, true), (true, false), (false, true)] {
            let mut settings = Settings::default();
            settings.modules.p7500.smooth_release = smooth;
            let mut test = Test::new(settings);
            let untick = |test: &mut Test| {
                if by_key {
                    test.fire(bind(ModuleId::Block7500));
                } else {
                    test.set(ModuleId::Block7500, false);
                }
            };
            test.set(ModuleId::Block7500, true);
            test.commands();
            if aiming {
                test.world.get().user_holds.push("MouseRight".into());
            }
            untick(&mut test);
            assert!(!test.controller.is_on(ModuleId::Block7500));
            if smooth && aiming {
                assert_eq!(test.commands(), hold);
                test.wait(Duration::from_millis(749));
                assert_eq!(test.commands(), []);
                test.wait(Duration::from_millis(1));
                assert_eq!(test.commands(), [set(Switch::PveOutbound, false)]);
            } else {
                assert_eq!(test.commands(), [set(Switch::Api, false)]);
                test.wait(Duration::from_secs(1));
                assert_eq!(test.commands(), []);
            }

            // Blocked already: nothing extra, and it stays blocked.
            test.set(ModuleId::Block7500, true);
            test.set(ModuleId::Ul3074, true);
            test.commands();
            untick(&mut test);
            test.wait(Duration::from_secs(1));
            assert_eq!(test.commands(), [set(Switch::Api, false)]);
            assert!(test.controller.is_on(ModuleId::Ul3074));
        }
    }
}

#[test]
fn a_smooth_release_ends_on_shutdown_and_before_75_damage() {
    let mut settings = ready_settings();
    settings.modules.p7500.smooth_release = true;
    for shutdown in [true, false] {
        let mut test = Test::with(settings.clone(), true, prepare);
        test.world.get().user_holds.push("MouseRight".into());
        test.set(ModuleId::Block7500, true);
        test.set(ModuleId::Block7500, false);
        assert!(test.running(MacroId::SmoothRelease));
        test.commands();
        if shutdown {
            test.controller.shutdown(test.now);
        } else {
            test.fire(bind(ModuleId::Damage75));
            assert!(test.running(MacroId::Damage75));
        }
        assert!(!test.running(MacroId::SmoothRelease));
        let free = Command::Set(Switch::PveOutbound, false);
        assert_eq!(test.commands().first(), Some(&free));
    }
}

#[test]
fn a_swap_keeps_its_upload_hold_after_a_smooth_release() {
    let mut settings = swap_settings();
    settings.modules.p7500.smooth_release = true;
    settings.swaps.profiles[1] = settings.swaps.profiles[0].clone();
    settings.swaps.profiles[1].port_3074 = false;
    let released = || {
        let mut test = Test::new(settings.clone());
        test.world.get().user_holds.push("MouseRight".into());
        test.set(ModuleId::Block7500, true);
        test.set(ModuleId::Block7500, false);
        assert!(test.running(MacroId::SmoothRelease));
        test
    };
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    let mut test = released();
    test.fire(swap);
    test.wait(Duration::from_secs(2));
    assert!(test.running(MacroId::Swap));
    assert!(test.controller.is_on(ModuleId::Ul3074), "the swap holds it");
    test.fire(swap);
    assert!(!test.controller.is_on(ModuleId::Ul3074));

    // A swap that holds nothing leaves the release alone.
    let mut test = released();
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(1)));
    assert!(test.running(MacroId::Swap));
    test.wait(Duration::from_millis(749));
    assert!(test.controller.is_on(ModuleId::Ul3074));
    test.wait(Duration::from_millis(1));
    assert!(!test.controller.is_on(ModuleId::Ul3074));
}

#[test]
fn unticking_7500_smoothly_is_logged_as_the_users_doing() {
    let mut settings = Settings::default();
    settings.modules.p7500.smooth_release = true;
    let mut test = Test::new(settings);
    test.world.get().user_holds.push("MouseRight".into());
    test.fire(bind(ModuleId::Block7500));
    test.fire(bind(ModuleId::Block7500));
    let log = logged(&mut test);
    let row = |cause| {
        let off = LogChange::Off;
        (Some(Port::P7500), "7500".to_owned(), off, cause)
    };
    assert!(log.contains(&row(LogCause::Key)), "{log:?}");
    assert!(!log.contains(&row(LogCause::Macro)), "{log:?}");
}

// ---- Gun pictures ----

fn press_f2(test: &mut Test, cursor: (i32, i32)) {
    for down in [true, false] {
        let key = Key::from_name("F2").unwrap();
        let event = HotkeyEvent::Input { key, down, cursor };
        test.controller.hotkey(event, test.now);
    }
    test.answer();
}

#[test]
fn a_gun_picture_is_taken_kept_and_cleared() {
    let gun = Gun::Lorentz;
    let target = PixelTarget::GunPicture(gun);
    let mut test = Test::new(Settings::default());
    assert!(test.snapshot().guns.is_empty());
    test.ui(UiCommand::StartPixelCapture(target));
    assert!(test.last_note().contains("Equip Lorentz Driver"));

    // The mouse would be in the picture.
    press_f2(&mut test, (519, 519));
    assert!(test.last_note().starts_with("Move the mouse off the gun"));
    assert!(test.shared.take_events().is_empty());
    assert!(test.snapshot().guns.is_empty());

    press_f2(&mut test, (1500, 900));
    let snapshot = test.snapshot();
    assert_eq!(snapshot.guns.len(), 1, "{:?}", snapshot.errors);
    assert_eq!(test.world.get().guns, snapshot.guns);
    assert_eq!(test.shared.take_events(), [AppEvent::CaptureEnded]);
    assert_eq!(test.last_note(), "Picture of Lorentz Driver saved");

    test.ui(UiCommand::ClearGunPicture(gun));
    assert!(test.snapshot().guns.is_empty());
    assert!(test.world.get().guns.is_empty());
}

#[test]
fn a_failed_gun_picture_keeps_the_old_one() {
    let target = PixelTarget::GunPicture(Gun::Duality);
    for fail in ["image", "save gun picture"] {
        let mut test = ready();
        test.world.get().fail.push(fail);
        test.ui(UiCommand::StartPixelCapture(target));
        press_f2(&mut test, (1500, 900));
        let snapshot = test.snapshot();
        assert_eq!(snapshot.guns[&Gun::Duality], picture(), "{fail}");
        assert_eq!(snapshot.errors.len(), 1, "{fail}");
        assert_eq!(test.shared.take_events(), [AppEvent::CaptureEnded]);
    }
    // An answer that comes after the user has given up.
    let mut test = ready();
    test.ui(UiCommand::StartPixelCapture(target));
    test.world.get().guns.clear();
    for down in [true, false] {
        let key = Key::from_name("F2").unwrap();
        let cursor = (1500, 900);
        let event = HotkeyEvent::Input { key, down, cursor };
        test.controller.hotkey(event, test.now);
    }
    test.ui(UiCommand::CancelCapture);
    test.answer();
    assert!(test.world.get().guns.is_empty());
}

// ---- Menus ----

#[test]
fn an_open_menu_is_seen_within_50_ms_but_only_for_the_crosshair() {
    let mut settings = Settings::default();
    settings.crosshair.enabled = true;
    let mut test = Test::new(settings.clone());
    test.wait(Duration::from_secs(1));
    let looks = test.world.get().looks;
    assert!((15..=25).contains(&looks), "{looks}");
    assert!(!test.shared.snapshot().game.in_menu);
    test.world.get().pointer = true;
    test.wait(MENU_GAP);
    assert!(test.shared.snapshot().game.in_menu, "published at once");
    // Looking at the game does not forget it.
    test.wait(LOOK_CLOSED);
    assert!(test.shared.snapshot().game.in_menu);
    test.world.get().pointer = false;
    test.wait(MENU_GAP);
    assert!(!test.shared.snapshot().game.in_menu);

    // Not without the setting, the crosshair, or Destiny in front.
    let mut shown = settings.clone();
    shown.crosshair.hide_in_menus = false;
    for (settings, focused) in [
        (shown, true),
        (Settings::default(), true),
        (settings, false),
    ] {
        let mut test = Test::new(settings);
        test.focus(focused);
        test.world.get().pointer = true;
        test.world.get().looks = 0;
        test.wait(Duration::from_secs(1));
        assert_eq!(test.world.get().looks, 0);
        assert!(!test.snapshot().game.in_menu);
    }
}

// ---- Finding the loadouts ----

/// Half the size that Dark's numbers are for, not in the corner of the screen.
const HALF: ScreenRect = ScreenRect {
    x: 100,
    y: 50,
    width: 1280,
    height: 720,
};

/// The middle of a slot, in a game window that is this large.
fn drawn_slot(game: Area, index: i32) -> Point {
    let scaled = |n: i32| n * game.height / 720;
    Point {
        x: game.x + scaled(79 + index % 4 * 64),
        y: game.y + scaled(258 + index / 4 * 64),
    }
}

/// Destiny with 20 loadout slots in 4 columns, if their page is open. Equal
/// pictures are only drawn once.
fn draw_loadouts(game: Area, page: bool) -> Option<ScreenImage> {
    static DRAWN: Mutex<Vec<(Area, bool, ScreenImage)>> = Mutex::new(Vec::new());
    let mut drawn = DRAWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = drawn.iter().find(|(g, p, _)| (*g, *p) == (game, page));
    if let Some((.., image)) = known {
        return Some(image.clone());
    }
    let area = ImageArea::Loadouts.area(game)?;
    let count = usize::try_from(area.width * area.height).ok()?;
    let mut gray = vec![if page { 50 } else { 90 }; count];
    let mut fill = |x: i32, y: i32, size: i32, level: u8| {
        for y in y - area.y..y - area.y + size {
            for x in x - area.x..x - area.x + size {
                gray[usize::try_from(y * area.width + x).unwrap()] = level;
            }
        }
    };
    if page {
        let size = 58 * game.height / 720;
        for index in 0..20 {
            let Point { x, y } = drawn_slot(game, index);
            let (x, y) = (x - size / 2, y - size / 2);
            fill(x, y, size, 197);
            let level = [30, 140, 90, 200, 60][usize::try_from(index % 5).unwrap()];
            fill(x + 2, y + 2, size - 4, level);
            fill(x + size / 3, y + size / 4, size / 3, 240);
        }
    }
    let rgb = gray.into_iter().flat_map(|level| [level; 3]).collect();
    let image = ScreenImage::new(area, game, rgb)?;
    drawn.push((game, page, image.clone()));
    Some(image)
}

/// The real search. It is slow without optimisation, so each is done once.
fn search_drawn(search: &SlotSearch) -> SlotsSeen {
    static DONE: Mutex<Vec<(SlotSearch, SlotsSeen)>> = Mutex::new(Vec::new());
    let done = || DONE.lock().unwrap_or_else(|e| e.into_inner());
    let known = done().iter().find(|(other, _)| other == search).cloned();
    if let Some((_, seen)) = known {
        return seen;
    }
    let seen = search.run();
    done().push((search.clone(), seen.clone()));
    seen
}

/// Slots from an earlier search, for another window.
fn old_slots() -> limiter_model::FoundSlots {
    limiter_model::FoundSlots {
        version: limiter_model::FoundSlots::VERSION,
        width: 1600,
        height: 900,
        points: vec![limiter_model::WindowPoint { x: 9, y: 9 }],
    }
}

/// Everything the other macros need, Destiny with loadouts, and old slots.
fn before_search() -> Test {
    let mut settings = ready_settings();
    settings.swaps.found_slots = Some(old_slots());
    Test::with(settings, true, |fake| {
        prepare(fake);
        fake.game.window = Some(HALF);
    })
}

fn found_slots(events: Vec<AppEvent>) -> Vec<limiter_model::FoundSlots> {
    let slots = |event| match event {
        AppEvent::SlotsFound(found) => Some(found),
        _ => None,
    };
    events.into_iter().filter_map(slots).collect()
}

/// Nothing is held and nothing new was saved.
fn assert_kept(test: &mut Test, what: &str) {
    assert!(!test.running(MacroId::SlotFinder), "{what}");
    let held = test.world.get().held.clone();
    assert!(held.is_empty(), "{what}: {held:?}");
    assert_eq!(found_slots(test.shared.take_events()), [], "{what}");
    let kept = &test.controller.settings.swaps.found_slots;
    assert_eq!(kept, &Some(old_slots()), "{what}");
    assert!(!test.world.get().watching, "{what}");
}

#[test]
fn loadouts_are_found_saved_and_used() {
    let mut test = before_search();
    // The user has clicked the button in Limiter's window.
    test.focus(false);
    assert_eq!(test.snapshot().slot_search, None);
    test.calls();
    test.ui(UiCommand::FindSlots);
    assert!(test.calls().contains(&"focus".to_owned()));
    test.focus(true);
    test.wait(Duration::from_millis(100));
    let search = test.snapshot().slot_search.clone().unwrap();
    assert!(search.running && !search.failed && !search.text.is_empty());
    // A second click changes nothing.
    let notes = test.snapshot().notifications.len();
    test.ui(UiCommand::FindSlots);
    assert_eq!(test.snapshot().notifications.len(), notes);

    test.wait(Duration::from_secs(40));
    let search = test.snapshot().slot_search.clone().unwrap();
    assert!(!search.running && !search.failed, "{search:?}");
    assert!(search.text.contains("20"), "{search:?}");
    let calls = test.calls();
    let mouse = |call: &String| {
        let mut kinds = ["click", "move", "turn"].into_iter();
        kinds.any(|kind| call.starts_with(kind)) || call.contains("Mouse(")
    };
    assert!(!calls.iter().any(mouse), "{calls:?}");
    assert!(test.world.get().held.is_empty());

    let found = found_slots(test.shared.take_events());
    let [found] = &found[..] else {
        panic!("not one result: {found:?}");
    };
    assert_eq!((found.width, found.height), (1280, 720));
    assert_eq!((found.points.len(), found.columns()), (20, 4));
    let game = map::macro_area(HALF);
    for (index, point) in (0..).zip(&found.points) {
        let real = drawn_slot(game, index);
        let off = (point.x + 100).abs_diff(real.x) + (point.y + 50).abs_diff(real.y);
        assert!(off <= 2, "{point:?} is not {real:?}");
    }

    // The UI owns the settings and sends them back.
    let mut settings = test.controller.settings.clone();
    settings.swaps.found_slots = Some(found.clone());
    settings.sanitize();
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    let saved = test.world.get().saved.clone().unwrap();
    assert_eq!(saved.swaps.found_slots.as_ref(), Some(found));
}

/// Whether the first mouse movement is to this loadout (zero-based).
fn first_move_is_to(calls: &[String], window: ScreenRect, index: i32) -> bool {
    let mut moves = calls.iter().filter_map(|call| call.strip_prefix("move "));
    let Some((x, y)) = moves.next().and_then(|at| at.split_once(' ')) else {
        return false;
    };
    let real = drawn_slot(map::macro_area(window), index);
    let near = |at: &str, real: i32| at.parse().is_ok_and(|at: i32| at.abs_diff(real) <= 2);
    near(x, real.x) && near(y, real.y)
}

#[test]
fn a_swap_finds_the_loadouts_by_itself_and_they_are_saved() {
    let mut test = before_search();
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    // Loadout 2, in this window, after it has moved, and in another one.
    let moved = ScreenRect {
        x: 0,
        y: 30,
        ..HALF
    };
    for (window, saves) in [(HALF, true), (moved, false), (WINDOW, true)] {
        test.world.get().game.window = Some(window);
        test.focus(true);
        test.calls();
        test.fire(swap);
        test.wait(Duration::from_secs(3));
        let calls = test.calls();
        assert!(first_move_is_to(&calls, window, 1), "{window:?}: {calls:?}");
        test.fire(swap);
        assert!(!test.running(MacroId::Swap));
        test.wait(Duration::from_secs(1));
        test.world.get().inventory = Inventory::default();
        let found = found_slots(test.shared.take_events());
        assert_eq!(found.len(), usize::from(saves), "{window:?}: {found:?}");
        // The window saves them.
        if let Some(found) = found.into_iter().next() {
            assert_eq!((found.width, found.height), (window.width, window.height));
            let mut settings = test.controller.settings.clone();
            settings.swaps.found_slots = Some(found);
            test.ui(UiCommand::SettingsChanged(Box::new(settings)));
        }
    }

    // Without slots it clicks nowhere, and what was saved stays.
    let saved = test.controller.settings.swaps.found_slots.clone();
    test.world.get().no_loadouts = true;
    test.calls();
    test.fire(swap);
    test.wait(Duration::from_secs(10));
    assert!(!test.running(MacroId::Swap));
    let calls = test.calls();
    assert!(
        !calls.iter().any(|call| call.starts_with("move")),
        "{calls:?}"
    );
    assert!(!test.snapshot().swap_result.clone().unwrap().good);
    assert_eq!(found_slots(test.shared.take_events()), []);
    assert_eq!(test.controller.settings.swaps.found_slots, saved);
    assert!(test.world.get().held.is_empty());
}

#[test]
fn a_search_that_fails_says_why_and_keeps_the_old_slots() {
    let mut test = before_search();
    test.world.get().no_loadouts = true;
    test.ui(UiCommand::FindSlots);
    test.wait(Duration::from_secs(95));
    let search = test.snapshot().slot_search.clone().unwrap();
    assert!(search.failed && !search.running, "{search:?}");
    assert!(search.text.contains("failed"), "{search:?}");
    assert_kept(&mut test, "no slots");
    assert!(!test.world.get().inventory.open);

    let mut test = before_search();
    test.world.get().fail.push("image");
    test.ui(UiCommand::FindSlots);
    test.wait(Duration::from_secs(10));
    let search = test.snapshot().slot_search.clone().unwrap();
    assert!(search.failed && search.text.contains("screen"));
    assert_kept(&mut test, "no picture");

    let mut test = before_search();
    test.world.get().game.window = None;
    test.ui(UiCommand::FindSlots);
    test.wait(Duration::from_secs(10));
    assert!(test.snapshot().slot_search.clone().unwrap().failed);
    assert_kept(&mut test, "no window");
}

/// Runs `check` with every way to stop a search, after each of these times in ms.
fn stop_searches(times: &[u64], check: impl Fn(&mut Test, &str, &str)) {
    let escape = |test: &mut Test| {
        let event = HotkeyEvent::Input {
            key: Key::from_name("Escape").unwrap(),
            down: true,
            cursor: (0, 0),
        };
        test.controller.hotkey(event, test.now);
    };
    type Stop<'a> = (&'a str, &'a dyn Fn(&mut Test));
    let stop: [Stop<'_>; 6] = [
        ("stop", &|test| test.ui(UiCommand::StopFindSlots)),
        ("escape", &escape),
        ("focus", &|test| test.focus(false)),
        ("pause", &|test| {
            test.set(ModuleId::GamePause, true);
            assert!(test.controller.is_on(ModuleId::GamePause));
        }),
        ("capture", &|test| {
            let profile = SwapProfileId::Numbered(0);
            let target = PixelTarget::AllSlots { profile };
            test.ui(UiCommand::StartPixelCapture(target));
            assert!(test.running(MacroId::Capture));
        }),
        ("shutdown", &|test| test.controller.shutdown(test.now)),
    ];
    for time in times {
        for (name, stop) in stop {
            let mut test = before_search();
            test.ui(UiCommand::FindSlots);
            test.wait(Duration::from_millis(*time));
            assert!(test.running(MacroId::SlotFinder), "{time}");
            stop(&mut test);
            check(&mut test, name, &format!("{name} after {time} ms"));
        }
    }
}

#[test]
fn a_stopped_search_lets_go_and_keeps_the_old_slots() {
    stop_searches(&[0, 10, 50, 200, 350], |test, name, what| {
        assert_eq!(found_slots(test.shared.take_events()), [], "{what}");
        if name != "shutdown" {
            // Whatever was on its way comes now.
            test.wait(Duration::from_secs(1));
        }
        let text = test.controller.slot_search().unwrap().text;
        assert!(text.starts_with("Search "), "{what}: {text}");
        assert_kept_after(test, name, what);
    });
}

#[test]
fn a_search_stopped_while_the_page_closes_has_worked() {
    stop_searches(&[500, 520], |test, name, what| {
        let found = found_slots(test.shared.take_events());
        // When the app ends, nobody is there any more to save them.
        if name != "shutdown" {
            let [found] = &found[..] else {
                panic!("{what}: {found:?}");
            };
            assert_eq!(found.points.len(), 20, "{what}");
        }
        let search = test.controller.slot_search().unwrap();
        assert!(!search.running && !search.failed, "{what}: {search:?}");
        assert!(search.text.starts_with("Found 20 "), "{what}: {search:?}");
        assert!(!test.running(MacroId::SlotFinder), "{what}");
        assert!(test.world.get().held.is_empty(), "{what}");
    });
}

/// [`assert_kept`], but shutting down does not watch the mouse any more.
fn assert_kept_after(test: &mut Test, name: &str, what: &str) {
    if name == "shutdown" {
        test.world.get().watching = false;
    }
    assert_kept(test, what);
}

#[test]
fn a_crash_during_a_search_puts_everything_back() {
    for step in ["press", "release"] {
        let mut test = before_search();
        test.world.get().panic.push(step);
        let run = AssertUnwindSafe(|| {
            test.ui(UiCommand::FindSlots);
            test.wait(Duration::from_secs(5));
        });
        assert!(catch_unwind(run).is_err(), "{step}");
        test.controller.shutdown(test.now);
        assert!(test.world.get().held.is_empty(), "{step}");
        assert_eq!(found_slots(test.shared.take_events()), [], "{step}");
        let saved = test.world.get().saved.clone().unwrap();
        assert_eq!(saved.swaps.found_slots, Some(old_slots()), "{step}");
    }
}

#[test]
fn a_search_and_the_other_input_macros_exclude_each_other() {
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    let others = ALONE.map(|(id, module, _)| (id, bind(module)));
    let others = others.into_iter().chain([(MacroId::Swap, swap)]);
    for (id, target) in others {
        let mut test = before_search();
        test.set(ModuleId::Block7500, true);
        test.ui(UiCommand::FindSlots);
        test.fire(target);
        assert!(!test.running(id), "{id:?} during a search");
        assert!(test.running(MacroId::SlotFinder), "disturbed by {id:?}");
        let note = test.last_note();
        assert!(
            note.ends_with("not started: Test detection is running"),
            "{note}"
        );

        let mut test = before_search();
        test.set(ModuleId::Block7500, true);
        test.fire(target);
        assert!(test.running(id), "{id:?}");
        test.ui(UiCommand::FindSlots);
        assert!(!test.running(MacroId::SlotFinder), "during {id:?}");
        assert!(test.running(id), "{id:?} was disturbed");
        let note = test.last_note();
        assert!(note.starts_with("Test detection not started: "), "{note}");
    }

    let mut test = before_search();
    test.set(ModuleId::GamePause, true);
    test.ui(UiCommand::FindSlots);
    assert!(!test.running(MacroId::SlotFinder));
    let text = "Test detection not started: Game Pause is on";
    assert_eq!(test.last_note(), text);
}

#[test]
fn what_starts_by_itself_gives_way_to_a_search() {
    let mut settings = ready_settings();
    settings.swaps.quick_open.enabled = true;
    settings.modules.dialogue_skip.enabled = true;
    let mut test = Test::with(settings, true, prepare);
    let inventory = |test: &mut Test| {
        let event = HotkeyEvent::Input {
            key: Key::from_name("F1").unwrap(),
            down: true,
            cursor: (0, 0),
        };
        test.controller.hotkey(event, test.now);
    };
    inventory(&mut test);
    assert!(test.running(MacroId::QuickOpen));
    test.ui(UiCommand::FindSlots);
    assert!(test.running(MacroId::SlotFinder));
    assert!(!test.running(MacroId::QuickOpen));
    inventory(&mut test);
    assert!(!test.running(MacroId::QuickOpen));
    let remote = ([1, 2, 3, 4], 30_000).into();
    test.engine(ProviderId::Tcp30k, EngineEvent::NewInstance { remote });
    assert!(!test.running(MacroId::Dialogue));
    assert!(test.running(MacroId::SlotFinder));
}

#[test]
fn a_late_result_of_a_slot_search_is_ignored() {
    let mut test = before_search();
    test.ui(UiCommand::FindSlots);
    let late = loop {
        test.now = test.controller.deadline().max(test.now);
        test.controller.tick(test.now);
        let answers = std::mem::take(&mut test.world.get().answers);
        for (owner, event) in answers {
            test.controller
                .message(Message::Sample(owner, event), test.now);
        }
        let mut answers = std::mem::take(&mut test.world.get().answers);
        match answers.pop() {
            Some(answer) if matches!(answer.1, Event::SlotsSeen { .. }) => break answer,
            other => test.world.get().answers.extend(other),
        }
    };
    assert_eq!(late.0, MacroId::SlotFinder);
    let deliver = |test: &mut Test| {
        let message = Message::Sample(late.0, late.1.clone());
        test.controller.message(message, test.now);
    };
    test.ui(UiCommand::StopFindSlots);
    test.calls();
    deliver(&mut test);
    assert_eq!(test.calls(), [] as [&str; 0], "after the end");
    assert_kept(&mut test, "after the end");

    test.ui(UiCommand::FindSlots);
    test.world.get().answers.clear();
    test.calls();
    deliver(&mut test);
    assert_eq!(test.calls(), [] as [&str; 0], "in the next run");
    assert!(test.running(MacroId::SlotFinder));
}

#[test]
fn a_search_ends_a_capture_and_tells_the_window() {
    let mut test = before_search();
    let profile = SwapProfileId::Numbered(0);
    test.ui(UiCommand::StartPixelCapture(PixelTarget::AllSlots {
        profile,
    }));
    test.ui(UiCommand::FindSlots);
    assert!(!test.running(MacroId::Capture));
    assert_eq!(test.shared.take_events(), [AppEvent::CaptureEnded]);
}

#[test]
fn a_failed_search_keeps_the_found_slots_that_were_saved_before() {
    let mut test = before_search();
    test.ui(UiCommand::FindSlots);
    test.wait(Duration::from_secs(40));
    let found = found_slots(test.shared.take_events());
    let [found] = &found[..] else {
        panic!("not one result: {found:?}");
    };
    let mut settings = test.controller.settings.clone();
    settings.swaps.found_slots = Some(found.clone());
    settings.sanitize();
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    let saved = test.world.get().saved.clone().unwrap();
    assert_eq!(saved.swaps.found_slots.as_ref(), Some(found));

    // A search without a window fails and leaves the saved result alone.
    test.world.get().game.window = None;
    test.ui(UiCommand::FindSlots);
    test.wait(Duration::from_secs(10));
    let search = test.snapshot().slot_search.clone().unwrap();
    assert!(search.failed && !search.running, "{search:?}");
    assert_eq!(found_slots(test.shared.take_events()), []);
    assert_eq!(
        test.controller.settings.swaps.found_slots.as_ref(),
        Some(found)
    );
    let saved = test.world.get().saved.clone().unwrap();
    assert_eq!(saved.swaps.found_slots.as_ref(), Some(found));
    assert!(!test.running(MacroId::SlotFinder));
    assert!(test.world.get().held.is_empty());
    assert!(!test.world.get().watching);
}

#[test]
fn a_search_ends_a_key_capture_but_not_when_it_cannot_start() {
    let mut test = before_search();
    test.calls();
    test.ui(UiCommand::StartKeyCapture(bind(ModuleId::Dl3074)));
    assert!(test.controller.key_capture.is_some());
    assert!(test.calls().contains(&"capture keys true".to_owned()));

    // A search that cannot start leaves the capture going.
    test.set(ModuleId::GamePause, true);
    test.ui(UiCommand::FindSlots);
    assert!(!test.running(MacroId::SlotFinder));
    assert!(test.controller.key_capture.is_some());
    assert!(!test.calls().contains(&"capture keys false".to_owned()));
    assert_eq!(test.shared.take_events(), []);

    test.set(ModuleId::GamePause, false);
    test.calls();
    test.ui(UiCommand::FindSlots);
    assert!(test.running(MacroId::SlotFinder));
    assert!(test.controller.key_capture.is_none());
    let calls = test.calls();
    assert!(
        calls.contains(&"capture keys false".to_owned()),
        "{calls:?}"
    );
    assert_eq!(test.shared.take_events(), [AppEvent::CaptureEnded]);
}

#[test]
fn a_search_with_blocks_on_shuts_down_cleanly_even_with_panics() {
    let steps = ["stop scripts", "resume", "release all", "save"];
    for panic in std::iter::once(None).chain(steps.into_iter().map(Some)) {
        let mut test = before_search();
        for module in [
            ModuleId::Dl3074,
            ModuleId::Ul27k,
            ModuleId::Block30k,
            ModuleId::Block7500,
        ] {
            test.set(module, true);
        }
        test.ui(UiCommand::FindSlots);
        test.wait(Duration::from_millis(200));
        assert!(test.running(MacroId::SlotFinder));
        let on: Vec<Switch> = test
            .controller
            .switches
            .iter()
            .filter(|(_, state)| state.since.is_some())
            .map(|(switch, _)| *switch)
            .collect();
        assert!(!on.is_empty());
        if let Some(step) = panic {
            test.world.get().panic.push(step);
        }
        test.forget();
        test.controller.shutdown(test.now);

        let state = test.world.get();
        let commands = state.commands.clone();
        let calls = state.calls.clone();
        let held = state.held.clone();
        let frozen = state.frozen;
        let saved = state.saved.is_some();
        drop(state);
        for switch in &on {
            assert!(
                commands.contains(&Command::Set(*switch, false)),
                "{panic:?}: {switch:?} was not turned off: {commands:?}"
            );
        }
        for step in ["release all", "stop scripts", "stop engine", "save"] {
            assert!(
                calls.iter().any(|call| call == step),
                "{panic:?}: {step} was not done: {calls:?}"
            );
        }
        assert!(held.is_empty(), "{panic:?}: input is still held: {held:?}");
        if panic != Some("resume") {
            assert!(!frozen, "{panic:?}: the game is still frozen");
        }
        if panic != Some("save") {
            assert!(saved, "{panic:?}: settings were not saved");
        }
        assert_eq!(found_slots(test.shared.take_events()), [], "{panic:?}");
        assert!(!test.running(MacroId::SlotFinder), "{panic:?}");
        assert_eq!(
            test.controller.settings.swaps.found_slots,
            Some(old_slots()),
            "{panic:?}"
        );
    }
}

#[test]
fn every_profile_finds_the_loadouts() {
    let mut settings = ready_settings();
    // The second profile uses loadout 15 only, which had no default point.
    settings.swaps.profiles[1] = settings.swaps.profiles[0].clone();
    settings.swaps.profiles[1].slots[1].enabled = false;
    settings.swaps.profiles[1].slots[14].enabled = true;
    let mut test = Test::with(settings, true, prepare);

    let swap = KeyTarget::Swap(SwapProfileId::Numbered(1));
    test.fire(swap);
    test.wait(Duration::from_secs(3));
    let calls = test.calls();
    assert!(first_move_is_to(&calls, WINDOW, 14), "{calls:?}");
    test.fire(swap);
    assert!(!test.running(MacroId::Swap));
    test.wait(Duration::from_secs(1));
    assert!(test.world.get().held.is_empty());
}

#[test]
fn slots_found_by_every_kind_of_swap_are_saved_and_looked_at_first() {
    let mut settings = ready_settings();
    settings.swaps.skip.duration_ms = 1000;
    settings.swaps.profiles[0].duration_ms = 1000;
    let targets = [
        (MacroId::Swap, KeyTarget::Swap(SwapProfileId::Numbered(0))),
        (MacroId::Dialogue, bind(ModuleId::DialogueSkip)),
    ];
    for (id, target) in targets {
        let mut test = Test::with(settings.clone(), true, prepare);
        for known in [false, true] {
            test.world.get().inventory = Inventory::default();
            test.world.get().slots_seen.clear();
            test.calls();
            test.fire(target);
            assert!(test.running(id), "{target:?}");
            if id == MacroId::Dialogue {
                let load = packet(true, 114, PacketOutcome::Passed);
                test.engine(ProviderId::Tcp30k, load);
            }
            test.wait(Duration::from_secs(10));
            assert!(!test.running(id), "{target:?}");
            // Loadout 2, both times.
            let calls = test.calls();
            assert!(first_move_is_to(&calls, WINDOW, 1), "{target:?}: {calls:?}");
            let seen = test.world.get().slots_seen.clone();
            let reused = seen.iter().any(|seen| seen == "SlotsSeen(Known)");
            assert_eq!(reused, known, "{target:?}: {seen:?}");

            let found = found_slots(test.shared.take_events());
            assert_eq!(found.len(), usize::from(!known), "{target:?}: {found:?}");
            // The window saves them.
            for found in found {
                assert_eq!(found.points.len(), 20);
                let mut settings = test.controller.settings.clone();
                settings.swaps.found_slots = Some(found);
                test.ui(UiCommand::SettingsChanged(Box::new(settings)));
            }
        }
    }
}

#[test]
fn a_settings_change_during_a_search_does_not_stop_it() {
    let mut test = before_search();
    test.ui(UiCommand::FindSlots);
    test.wait(Duration::from_millis(100));
    assert!(test.running(MacroId::SlotFinder));
    let mut settings = test.controller.settings.clone();
    settings.swaps.found_slots = None;
    settings.general.volume = 0;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    assert!(test.running(MacroId::SlotFinder));
    test.wait(Duration::from_secs(40));
    let found = found_slots(test.shared.take_events());
    let [found] = &found[..] else {
        panic!("not one result: {found:?}");
    };
    assert_eq!((found.width, found.height), (1280, 720));
    assert_eq!(found.points.len(), 20);
    assert!(!test.running(MacroId::SlotFinder));
    assert!(test.world.get().held.is_empty());
    // What the user changed stays changed until the window saves the result.
    assert_eq!(test.controller.settings.swaps.found_slots, None);
    assert_eq!(test.controller.settings.general.volume, 0);
    let saved = test.world.get().saved.clone().unwrap();
    assert_eq!(saved.general.volume, 0);
}

// ---- The pace of a swap ----

/// A 30K connection that sends every loadout the user clicks.
struct Uploads {
    sent: u64,
}

impl Uploads {
    fn report(&self, test: &mut Test) {
        let event = EngineEvent::Upload {
            remote: ([1, 2, 3, 4], 30_000).into(),
            local_port: 5000,
            sent: self.sent,
            acknowledged: self.sent,
            open: true,
        };
        test.engine(ProviderId::Tcp30k, event);
    }

    /// Until the swap has ended. Every loadout is 100 bytes more than the last.
    fn play(&mut self, test: &mut Test) {
        let mut size = 2500;
        for _ in 0..4000 {
            test.wait(Duration::from_millis(5));
            let left = "press Mouse(Left)".to_owned();
            if test.calls().contains(&left) {
                self.sent += size;
                size += 100;
                self.report(test);
            }
            if !test.running(MacroId::Swap) {
                return;
            }
        }
        panic!("the swap does not end");
    }
}

/// Loadouts 2 and 3 in turn until three were sent, then loadout 1.
fn paced_settings() -> Settings {
    let mut settings = swap_settings();
    let profile = &mut settings.swaps.profiles[0];
    profile.end_on = limiter_model::SwapEnd::Sent;
    profile.sent_count = 3;
    profile.at_most_ms = 5000;
    profile.slots[2].enabled = true;
    settings
}

#[test]
fn a_swap_knows_the_30k_connection_from_before_its_start() {
    for change in [false, true] {
        let mut settings = paced_settings();
        let mut test = Test::new(settings.clone());
        let mut uploads = Uploads { sent: 700 };
        // Nothing runs, so nothing asks for packets.
        assert!(!test.controller.macros.needs_packets());
        uploads.report(&mut test);
        if change {
            // New settings must not make the macros forget it.
            settings.general.volume = 3;
            settings.swaps.profiles[0].click_delay_ms = 30;
            test.ui(UiCommand::SettingsChanged(Box::new(settings)));
            test.focus(false);
            test.focus(true);
        }
        test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
        uploads.play(&mut test);

        let result = test.snapshot().swap_result.clone().unwrap();
        assert_eq!(result.name, "Profile 1");
        assert!(result.good, "{result:?}");
        for part in [
            "Swap done. Swaps 3 / 3",
            "4 clicks, 4 sent, 4 confirmed, 0 missed",
            "Ending loadout confirmed.",
        ] {
            assert!(result.text.contains(part), "{part}: {result:?}");
        }
    }
}

#[test]
fn dialogue_skip_knows_the_30k_connection_too() {
    // The time limit falls into every part of a click, also while the button is
    // down.
    for at_most_ms in (4900..5100).step_by(10) {
        let mut settings = paced_settings();
        settings.swaps.skip = settings.swaps.profiles[0].clone();
        settings.swaps.skip.at_most_ms = at_most_ms;
        let mut test = Test::new(settings);
        Uploads { sent: 700 }.report(&mut test);
        test.fire(bind(ModuleId::DialogueSkip));
        test.engine(ProviderId::Tcp30k, packet(true, 114, PacketOutcome::Passed));
        // Nothing is sent, so all clicks count as missed.
        test.wait(Duration::from_secs(9));
        assert!(!test.running(MacroId::Dialogue));
        let result = test.snapshot().swap_result.clone().unwrap();
        assert_eq!((&result.name[..], result.good), ("Skip profile", false));
        assert!(result.text.contains(" missed"), "{result:?}");
        assert!(!result.text.contains("No 30K connection"), "{result:?}");
    }
}

#[test]
fn only_the_result_of_a_swap_becomes_a_notification() {
    // Nothing comes after the last send, so its last progress and its result
    // come at once.
    let mut settings = paced_settings();
    let profile = &mut settings.swaps.profiles[0];
    profile.port_3074 = false;
    profile.ending_loadout = 0;
    profile.close_inventory = false;
    // The game sends it after the click, and later than the click delay.
    profile.click_confirm_ms = 1;
    profile.click_delay_ms = 1;
    let mut test = Test::new(settings);
    let mut uploads = Uploads { sent: 0 };
    uploads.report(&mut test);
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    uploads.play(&mut test);
    let snapshot = test.snapshot();
    let result = snapshot.swap_result.clone().unwrap();
    assert!(result.good, "{result:?}");
    let notes: Vec<_> = snapshot.notifications.iter().map(|n| &n.text).collect();
    assert_eq!(notes, [&result.text]);
}

#[test]
fn the_result_of_a_swap_outlasts_its_notification() {
    let mut test = Test::new(paced_settings());
    let mut uploads = Uploads { sent: 0 };
    uploads.report(&mut test);
    let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
    test.fire(swap);
    uploads.play(&mut test);
    let result = test.snapshot().swap_result.clone().unwrap();
    assert_eq!(test.last_note(), result.text, "in full");
    test.wait(NOTE_TIME + Duration::from_secs(1));
    assert_eq!(test.last_note(), result.text, "long enough to read");
    // A shorter one that comes later goes first.
    test.set(ModuleId::GamePause, true);
    test.ui(UiCommand::FindSlots);
    test.set(ModuleId::GamePause, false);
    assert_eq!(test.snapshot().notifications.len(), 2);
    test.wait(NOTE_TIME);
    assert_eq!(test.last_note(), result.text);
    test.wait(RESULT_TIME);
    assert_eq!(test.last_note(), "");
    assert_eq!(test.snapshot().swap_result.as_ref(), Some(&result));

    // One that does not start is no result.
    test.focus(false);
    test.fire(swap);
    assert_eq!(test.snapshot().swap_result.as_ref(), Some(&result));
    // One that is stopped has its numbers so far.
    test.focus(true);
    test.fire(swap);
    test.wait(Duration::from_secs(1));
    test.fire(swap);
    let stopped = test.snapshot().swap_result.clone().unwrap();
    assert!(stopped.text.starts_with("Swap cancelled. "), "{stopped:?}");
    assert!(stopped.text.contains(" missed."), "{stopped:?}");
    assert!(!stopped.good);
}

// ---- The test log ----

/// With the test log on, in a folder that is deleted afterwards.
struct Logged {
    test: Test,
    path: PathBuf,
    _folder: tempfile::TempDir,
}

impl Logged {
    fn new(mut settings: Settings) -> Self {
        settings.general.test_log = true;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("TestLogs").join("log.jsonl");
        let test = Test::with(settings, true, |fake| {
            prepare(fake);
            fake.test_log = Some(path.clone());
            fake.key = Some(Secret::new(KEY));
        });
        Self {
            test,
            path,
            _folder: folder,
        }
    }

    /// Ends the app and returns the file.
    fn text(mut self) -> String {
        self.test.controller.shutdown(self.test.now);
        let text = std::fs::read_to_string(&self.path).unwrap();
        if std::env::var_os("SHOW_TEST_LOG").is_some() {
            println!("{text}");
        }
        text
    }

    fn lines(self) -> Vec<Value> {
        let text = self.text();
        let lines = text.lines().map(serde_json::from_str);
        lines.collect::<Result<_, _>>().unwrap()
    }
}

const KEY: &str = "0123456789abcdef0123456789abcdef";

fn of<'a>(lines: &'a [Value], event: &str) -> Vec<&'a Value> {
    lines.iter().filter(|line| line["event"] == event).collect()
}

fn ms(line: &Value) -> f64 {
    line["ms"].as_f64().unwrap()
}

#[test]
fn without_the_switch_there_is_no_test_log() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("log.jsonl");
    let mut test = Test::with(ready_settings(), true, |fake| {
        prepare(fake);
        fake.test_log = Some(path.clone());
    });
    test.fire(bind(ModuleId::GroundSkate));
    test.wait(Duration::from_secs(1));
    assert!(test.controller.test_log.is_none());
    assert!(test.controller.running_since.is_empty());
    assert!(!test.calls().iter().any(|call| call == "start test log"));
    test.controller.shutdown(test.now);
    assert!(!path.exists());

    // Turned on and off while the app runs.
    let mut settings = ready_settings();
    for on in [true, false] {
        settings.general.test_log = on;
        test.ui(UiCommand::SettingsChanged(Box::new(settings.clone())));
        assert_eq!(test.controller.test_log.is_some(), on);
    }
}

#[test]
fn the_test_log_begins_with_what_matters() {
    let mut settings = ready_settings();
    settings.modules.p7500.damage_75_untick_ms = 1200;
    settings.swaps.profiles[1].watch_tolerance = 33;
    let lines = Logged::new(settings).lines();
    let first = &lines[0];
    assert_eq!(first["event"], "log_started");
    assert_eq!(first["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(first["game_window"], serde_json::json!([1920, 1080]));
    let settings = &first["settings"];
    assert_eq!(settings["damage_75_untick_ms"], 1200);
    assert_eq!(settings["ground_skate"]["swap_to_sword"], true);
    assert_eq!(settings["swaps"][1]["profile"], "2");
    assert_eq!(settings["swaps"][1]["watch_tolerance"], 33);
    for name in ["end_on", "pace", "click_delay_ms"] {
        assert!(!settings["swaps"][0][name].is_null(), "{name}");
    }
}

#[test]
fn the_test_log_has_every_key_of_ground_skate_with_its_time() {
    let mut log = Logged::new(ready_settings());
    log.test.wait(Duration::from_millis(500));
    log.test.fire(bind(ModuleId::GroundSkate));
    log.test.wait(Duration::from_secs(1));
    // Cancelled half way.
    log.test.fire(bind(ModuleId::GroundSkate));
    log.test.wait(Duration::from_millis(10));
    log.test.set(ModuleId::GroundSkate, false);
    let lines = log.lines();
    let starts = of(&lines, "macro_start");
    assert_eq!(starts[0]["macro"], "GroundSkate");
    assert_eq!(starts[0]["swap_to_sword"], true);
    let start = ms(starts[0]);
    assert_eq!(start, 500.0);
    let inputs = of(&lines, "input");
    let inputs: Vec<_> = inputs
        .iter()
        .map(|i| {
            let (key, down) = (i["key"].as_str().unwrap(), i["down"].as_bool().unwrap());
            ((ms(i) - start).round() as u64, key, down)
        })
        .collect();
    let (jump, attack, dive) = ("Space", "MouseLeft", "X");
    assert_eq!(
        inputs[..10],
        [
            (0, "Key3", true),
            (35, "Key3", false),
            (600, jump, true),
            (610, attack, true),
            (635, jump, false),
            (645, attack, false),
            (710, jump, true),
            (720, dive, true),
            (745, jump, false),
            (755, dive, false),
        ]
    );
    assert_eq!(inputs[10..], [(1000, "Key3", true), (1010, "Key3", false)]);
    let results = of(&lines, "macro_result");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["result"], "completed");
    assert_eq!(results[0]["duration_ms"], 755.0);
    assert_eq!(results[1]["result"], "cancelled");
    assert_eq!(results[1]["text"], "GroundSkate cancelled.");
    // Everything is let go of before the result.
    assert_eq!(lines.iter().rposition(|l| l["event"] == "input"), {
        let last = lines.iter().rposition(|l| l["event"] == "macro_result");
        last.map(|last| last - 1)
    });
}

#[test]
fn the_test_log_has_the_steps_of_75_damage() {
    let mut log = Logged::new(ready_settings());
    log.test.tap(ModuleId::Damage75);
    log.test.wait(Duration::from_secs(5));
    log.test.fire(bind(ModuleId::Damage75));
    log.test.wait(Duration::from_secs(1));
    let lines = log.lines();
    let start = of(&lines, "macro_start")[0];
    assert_eq!(start["macro"], "75 Damage");
    assert_eq!(start["untick_ms"], 1500);
    let mut steps = Vec::new();
    for line in &lines {
        let on = |name: &str| line[name].as_bool().unwrap();
        match line["event"].as_str().unwrap() {
            "input" => {
                let step = line["step"].as_str().unwrap();
                steps.push((step, on("down"), ms(line)));
            }
            "block" if line["block"] == "7500" => {
                assert_eq!(line["macro"], "75 Damage");
                assert_eq!(line["source"], "macro");
                steps.push(("7500", on("on"), ms(line)));
            }
            _ => {}
        }
    }
    let names: Vec<_> = steps.iter().map(|(name, on, _)| (*name, *on)).collect();
    let expected = [
        // Duality is equipped, so the first click is on Lorentz Driver.
        ("7500", true),
        ("inventory", true),
        ("inventory", false),
        ("click", true),
        ("click", false),
        ("inventory", true),
        ("inventory", false),
        ("aim", true),
        ("shot", true),
        ("7500", false),
        ("shot", false),
        ("aim", false),
        // The next round begins with Duality.
        ("inventory", true),
        ("inventory", false),
        ("click", true),
        ("click", false),
        ("7500", true),
        ("click", true),
        ("click", false),
    ];
    assert!(names.starts_with(&expected), "{names:?}");
    // The start is the tick, and later ticks come right before Lorentz Driver.
    assert_eq!(steps[0].2, ms(start));
    assert_eq!((steps[17].2 - steps[16].2).round(), 185.0);
    let time = |step, on| steps.iter().find(|s| (s.0, s.1) == (step, on)).unwrap().2;
    assert_eq!((time("7500", false) - time("shot", true)).round(), 50.0);
    let closed = steps
        .iter()
        .rfind(|s| (s.0, s.1) == ("inventory", false) && s.2 < time("shot", true));
    assert_eq!((time("7500", false) - closed.unwrap().2).round(), 1500.0);
    assert_eq!(of(&lines, "macro_result")[0]["result"], "cancelled");
}

#[test]
fn the_test_log_has_the_numbers_of_a_swap() {
    let mut log = Logged::new(paced_settings());
    let mut uploads = Uploads { sent: 700 };
    uploads.report(&mut log.test);
    log.test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    uploads.play(&mut log.test);
    let text = log.test.snapshot().swap_result.clone().unwrap().text;
    let lines = log.lines();
    let start = of(&lines, "macro_start")[0];
    for (name, value) in [
        ("macro", "Loadout swap"),
        ("profile", "1"),
        ("end_on", "sent"),
        ("pace", "sent"),
    ] {
        assert_eq!(start[name], value);
    }
    let result = of(&lines, "macro_result")[0];
    assert_eq!(result["result"], "completed");
    assert_eq!(result["text"], text);
    for (name, value) in [
        ("wanted", 3),
        ("clicks", 4),
        ("sent", 4),
        ("confirmed", 4),
        ("missed", 0),
        ("counted", 3),
        ("seen_at_watch_point", 0),
    ] {
        assert_eq!(result[name], value, "{name}");
    }
    let bytes = serde_json::json!([2500, 2600, 2700, 2800]);
    assert_eq!(result["bytes_per_click"], bytes);
    assert!(result["clicking_ms"].as_f64().unwrap() > 0.0);
    // The swap holds 3074 upload from its start to its end.
    let blocks = of(&lines, "block");
    let blocks: Vec<_> = blocks.iter().map(|b| (&b["block"], &b["on"])).collect();
    assert_eq!(blocks.len(), 2);
    assert!(ms(start) <= ms(of(&lines, "block")[0]));
    assert!(ms(of(&lines, "block")[1]) <= ms(result));

    // One that cannot start has no numbers, not even those from before.
    let mut log = Logged::new(paced_settings());
    log.test.focus(false);
    log.test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    let lines = log.lines();
    assert!(of(&lines, "macro_start").is_empty());
    let result = of(&lines, "macro_result")[0];
    assert_eq!(result["result"], "focus lost");
    assert!(result["clicks"].is_null() && result["duration_ms"].is_null());
}

#[test]
fn the_test_log_has_blocks_windows_and_the_game() {
    let mut log = Logged::new(swap_settings());
    let test = &mut log.test;
    test.fire(bind(ModuleId::Dl3074));
    test.set(ModuleId::Dl3074, false);
    test.fire(bind(ModuleId::Reinject3074));
    for n in 0..40 {
        test.ui(UiCommand::WindowChanged {
            window: AppWindow::Overlay,
            opened: n % 2 == 0,
            reason: WindowReason::GameStarted,
        });
    }
    test.ui(UiCommand::MainWindowFocus(true));
    test.ui(UiCommand::MainWindowFocus(false));
    test.world.get().game = GameState::default();
    test.wait(LOOK_CLOSED);
    test.world.get().game = GameState {
        running: true,
        window: Some(WINDOW),
        ..GameState::default()
    };
    test.wait(LOOK_CLOSED);
    let lines = log.lines();
    let get = |event, name: &str| -> Vec<Value> {
        let lines = of(&lines, event).into_iter();
        lines.map(|line| line[name].clone()).collect()
    };
    assert_eq!(get("block", "block"), ["3074 DL", "3074 DL"]);
    assert_eq!(get("block", "on"), [true, false]);
    assert_eq!(get("block", "source"), ["keybind", "app window"]);
    assert_eq!(get("module_used", "module"), ["Reinject"]);
    // All of them, unlike on the Log page.
    assert_eq!(get("window", "window").len(), 40);
    assert_eq!(get("window", "reason")[0], "game started");
    assert_eq!(get("limiter_window", "focused"), [true, false]);
    assert_eq!(get("game", "running"), [false, true]);
    assert_eq!(get("game", "window")[1], serde_json::json!([1920, 1080]));
}

#[test]
fn nothing_about_the_user_gets_into_the_test_log() {
    let mut settings = ready_settings();
    settings.general.bungie_name = "Somebody#4321".into();
    settings.general.background = Some(r"C:\Users\somebody\picture.png".into());
    settings.swaps.quick_open.enabled = true;
    let mut log = Logged::new(settings);
    let test = &mut log.test;
    let cursor = (54321, 65432);
    for name in ["Q", "MouseRight", "F13"] {
        for down in [true, false] {
            let key = Key::from_name(name).unwrap();
            let event = HotkeyEvent::Input { key, down, cursor };
            test.controller.hotkey(event, test.now);
        }
    }
    // The user holds the key that the macro wants.
    test.world.get().user_holds.push("Space".into());
    test.fire(bind(ModuleId::GroundSkate));
    test.wait(Duration::from_secs(1));
    test.engine(ProviderId::Tcp30k, packet(true, 100, PacketOutcome::Passed));
    let text = log.text();
    assert!(text.contains("GroundSkate"));
    for secret in [
        KEY,
        "Somebody",
        "4321",
        "somebody",
        "Users",
        "54321",
        "65432",
        "\"Q\"",
        "MouseRight",
        "F13",
        "Space",
        "1.2.3",
        "30000",
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[test]
fn the_test_log_gets_the_numbers_once_a_minute_and_only_while_it_is_on() {
    let mut test = Test::new(Settings::default());
    test.wait(Duration::from_secs(300));
    assert_eq!(test.world.get().measured, 0);

    let mut log = Logged::new(ready_settings());
    log.test.wait(Duration::from_secs(150));
    assert_eq!(log.test.world.get().measured, 3, "at 0, 60 and 120 s");
    assert_eq!(log.test.world.get().engine_asked, 0);
    let numbers = || Message::Health(limiter_platform::health::Health::default());
    for _ in 0..2 {
        log.test
            .engine(ProviderId::Tcp30k, packet(true, 100, PacketOutcome::Passed));
    }
    log.test.controller.handled(4, Duration::from_millis(3));
    log.test.controller.message(numbers(), log.test.now);
    log.test.ui(UiCommand::PauseTraffic(true));
    log.test.controller.message(numbers(), log.test.now);
    assert_eq!(log.test.world.get().engine_asked, 2, "once for each line");
    let lines = log.lines();
    let health = of(&lines, "health");
    let text = format!("{health:?}");
    assert!(!text.contains("1.2.3") && !text.contains("30000"), "{text}");
    assert_eq!(health[0]["packets"]["30K"], 2);
    assert_eq!(health[0]["controller"]["most_waiting"], 4);
    assert_eq!(health[0]["controller"]["longest_ms"], 3.0);
    assert_eq!(health[0]["on"]["traffic"], true);
    assert_eq!(health[0]["engine"]["3074"]["mode"], "watching");
    // They count from one line to the next.
    assert_eq!(health[1]["packets"]["30K"], 0);
    assert_eq!(health[1]["controller"]["most_waiting"], 0);
    assert_eq!(health[1]["on"]["traffic"], false);
}

#[test]
fn a_macro_has_exactly_its_ports_made_ready_when_it_starts() {
    use ProviderId::{Players27k, Tcp30k, Tcp7500, Xbox3074};
    let prepared = |test: &Test| {
        let all = std::mem::take(&mut test.world.get().prepared);
        assert!(all.iter().all(|(_, time)| *time == PREPARE));
        all.into_iter().map(|(p, _)| p).collect::<Vec<_>>()
    };
    let ready = |settings| Test::with(settings, true, prepare);
    for (module, ports) in [
        // At the start, and with the first tick of 7500.
        (
            ModuleId::Damage75,
            &[Tcp7500, Xbox3074, Tcp7500, Xbox3074][..],
        ),
        (ModuleId::LoadManipulation, &[Tcp30k]),
        (ModuleId::DialogueSkip, &[]),
        (ModuleId::GroundSkate, &[]),
        (ModuleId::WishWall, &[]),
        (ModuleId::GamePause, &[]),
        // The tick itself is enough.
        (ModuleId::Dl3074, &[]),
    ] {
        let mut by_key = ready(ready_settings());
        by_key.tap(module);
        by_key.wait(Duration::from_millis(300));
        assert!(by_key.controller.is_on(module), "{module:?}");
        assert_eq!(prepared(&by_key), ports, "{module:?}");
        let mut by_click = ready(ready_settings());
        by_click.set(module, true);
        assert_eq!(prepared(&by_click), ports, "{module:?}");
    }
    for (p3074, p3074_dl, p27k, p27k_dl, ports) in [
        (true, false, false, false, &[Xbox3074][..]),
        (false, true, false, true, &[Xbox3074, Players27k]),
        (false, false, true, false, &[Players27k]),
        (false, false, false, false, &[]),
    ] {
        let mut settings = ready_settings();
        let profile = &mut settings.swaps.profiles[0];
        (profile.port_3074, profile.port_3074_dl) = (p3074, p3074_dl);
        (profile.port_27k, profile.port_27k_dl) = (p27k, p27k_dl);
        let mut test = ready(settings);
        test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
        assert!(test.running(MacroId::Swap));
        assert_eq!(prepared(&test), ports);
    }
    // One that does not start needs nothing.
    let mut test = ready(ready_settings());
    test.focus(false);
    test.set(ModuleId::Damage75, true);
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    assert_eq!(prepared(&test), []);
}

#[test]
fn every_round_of_75_damage_has_its_ports_made_ready() {
    let mut test = Test::with(ready_settings(), true, prepare);
    damage_75_holds(&mut test);
    for round in 0..4 {
        test.world.get().prepared.clear();
        // Until 7500 has gone off and on again.
        for on in [false, true] {
            let start = test.now;
            while test.controller.is_on(ModuleId::Block7500) != on {
                assert!(test.now < start + PREPARE, "round {round}");
                test.wait(Duration::from_millis(5));
            }
        }
        let expected = [ProviderId::Tcp7500, ProviderId::Xbox3074].map(|p| (p, PREPARE));
        assert_eq!(test.world.get().prepared, expected, "round {round}");
    }
}

#[test]
fn smooth_release_has_3074_ready_for_as_long_as_7500_is_on() {
    for smooth in [true, false] {
        let mut settings = Settings::default();
        settings.modules.p7500.smooth_release = smooth;
        let mut test = Test::new(settings);
        test.wait(Duration::from_secs(60));
        assert_eq!(test.world.get().prepared, [], "nothing is ticked");
        test.fire(bind(ModuleId::Block7500));
        let mut until = test.now;
        // Longer than it is prepared for at once.
        for _ in 0..60 {
            for (provider, time) in std::mem::take(&mut test.world.get().prepared) {
                assert!(smooth, "only for Smooth release");
                assert_eq!(provider, ProviderId::Xbox3074);
                until = test.now + time;
            }
            assert_eq!(test.now < until, smooth);
            test.wait(Duration::from_secs(1));
        }
        test.fire(bind(ModuleId::Block7500));
        test.world.get().prepared.clear();
        assert!(until <= test.now + PREPARE);
        test.wait(Duration::from_secs(60));
        assert_eq!(test.world.get().prepared, [], "not once 7500 is off");
    }
}

#[test]
fn pausing_traffic_lets_go_of_what_is_held_and_closes_the_engine() {
    let mut test = Test::new(Settings::default());
    test.set(ModuleId::Dl3074, true);
    test.fire(bind(ModuleId::LoadManipulation));
    test.fire(bind(ModuleId::GamePause));
    test.forget();
    test.ui(UiCommand::PauseTraffic(true));
    let calls = test.calls();
    let at = |call: &str| calls.iter().position(|c| c == call).expect(call);
    // What is held is sent when its switch goes off, so before the engine stops.
    for switch in [Switch::PveInbound, Switch::LoadHold] {
        assert!(at(&format!("send {:?}", Command::Set(switch, false))) < at("stop engine"));
    }
    assert!(test.snapshot().traffic_paused);
    assert!(!test.running(MacroId::Load));
    assert!(
        test.controller.is_on(ModuleId::GamePause),
        "needs no traffic"
    );

    // Nothing starts it again, and the user hears why.
    let mut settings = Settings::default();
    settings.modules.size_filters.p27k.on = true;
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
    for module in [
        ModuleId::Dl3074,
        ModuleId::Reinject3074,
        ModuleId::LoadManipulation,
        ModuleId::DialogueSkip,
        ModuleId::Damage75,
    ] {
        test.fire(bind(module));
        assert!(!test.controller.is_on(module), "{module:?}");
        assert!(test.last_note().contains("traffic handling is paused"));
        test.controller.notes.clear();
    }
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    assert!(!test.running(MacroId::Swap));
    test.wait(Duration::from_secs(60));
    let calls = test.calls();
    assert!(!calls
        .iter()
        .any(|c| c.starts_with("send") || c == "start engine"));
    assert_eq!(test.snapshot().errors.len(), 1);
    assert_eq!(test.snapshot().errors[0].message, TRAFFIC_PAUSED);

    test.forget();
    test.ui(UiCommand::PauseTraffic(false));
    assert!(test.calls().contains(&"start engine".to_owned()));
    assert!(test.snapshot().errors.is_empty() && !test.snapshot().traffic_paused);
    let commands = test.commands();
    assert!(commands.is_empty() || !commands.contains(&Command::Set(Switch::PveInbound, true)));
    test.set(ModuleId::Dl3074, true);
    assert_eq!(test.commands(), [Command::Set(Switch::PveInbound, true)]);
}

#[test]
fn pausing_traffic_ends_a_swap_and_75_damage_with_nothing_left_held() {
    let mut test = Test::new(swap_settings());
    test.fire(KeyTarget::Swap(SwapProfileId::Numbered(0)));
    test.wait(Duration::from_millis(700));
    assert!(test.running(MacroId::Swap));
    test.ui(UiCommand::PauseTraffic(true));
    test.wait(Duration::from_secs(1));
    assert!(!test.running(MacroId::Swap));
    assert_eq!(test.world.get().held, []);

    let mut test = Test::with(ready_settings(), true, prepare);
    test.tap(ModuleId::Damage75);
    test.wait(Duration::from_millis(900));
    assert!(test.running(MacroId::Damage75));
    assert!(!test.controller.macros.needs_input(), "it ignores the user");
    test.ui(UiCommand::PauseTraffic(true));
    test.wait(Duration::from_secs(1));
    assert!(!test.running(MacroId::Damage75));
    assert!(!test.controller.is_on(ModuleId::Block7500));
    assert_eq!(test.world.get().held, []);
}

#[test]
fn a_test_log_that_cannot_be_written_stops_nothing() {
    let mut settings = ready_settings();
    settings.general.test_log = true;
    // At once, and later.
    for later in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let mut test = Test::with(settings.clone(), true, |fake| {
            prepare(fake);
            fake.test_log = later.then(|| file.join("log.jsonl"));
        });
        test.fire(bind(ModuleId::GroundSkate));
        if later {
            let start = Instant::now();
            while !test.world.get().test_log_failed {
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::yield_now();
            }
            test.controller.message(Message::TestLogFailed, test.now);
        }
        assert!(test.controller.test_log.is_none());
        assert!(test.running(MacroId::GroundSkate));
        test.wait(Duration::from_secs(1));
        assert!(!test.running(MacroId::GroundSkate));
        let presses = test.calls();
        let presses = presses.iter().filter(|c| c.starts_with("press"));
        assert_eq!(presses.count(), 5);

        // Said once, and the switch goes off.
        test.controller.message(Message::TestLogFailed, test.now);
        assert!(test.shared.take_events().contains(&AppEvent::TestLogFailed));
        let row = |row: &Arc<LogRow>| (row.name.clone(), row.change, row.cause);
        let rows: Vec<_> = test.snapshot().log.iter().map(row).collect();
        let about = ("Test log".to_owned(), LogChange::Off, LogCause::WriteError);
        assert_eq!(rows.iter().filter(|row| **row == about).count(), 1);
        assert!(!test.controller.settings.general.test_log);
    }
}

fn media_calls(test: &Test, what: &str) -> Vec<String> {
    let mut calls = test.calls();
    calls.retain(|call| call.starts_with(what));
    calls
}

fn change(test: &mut Test, edit: impl FnOnce(&mut Settings)) {
    let mut settings = test.controller.settings.clone();
    edit(&mut settings);
    test.ui(UiCommand::SettingsChanged(Box::new(settings)));
}

fn a_track(title: &str) -> MediaEvent {
    MediaEvent::State(MediaState::Track(media::NowPlaying {
        title: title.into(),
        artist: "secret artist".into(),
        album: String::new(),
        state: media::PlayState::Playing,
        position: Duration::ZERO,
        read_at: Instant::now(),
        length: Duration::from_secs(60),
    }))
}

#[test]
fn spotify_is_watched_only_while_its_widget_is_on_and_forgotten_after() {
    let mut test = Test::new(Settings::default());
    test.wait(LOOK_CLOSED);
    assert_eq!(media_calls(&test, "watch media"), Vec::<String>::new());
    change(&mut test, |s| s.overlay.now_playing.enabled = true);
    assert_eq!(media_calls(&test, "watch media"), ["watch media Some(1)"]);

    let cover = Cover(vec![1, 2, 3].into());
    test.controller
        .message(Message::Media(1, MediaEvent::Cover(Some(cover))), test.now);
    test.controller
        .message(Message::Media(1, a_track("secret title")), test.now);
    test.wait(Duration::from_secs(1));
    let NowPlaying::Track(track) = test.shared.snapshot().now_playing.clone() else {
        panic!("no track");
    };
    assert_eq!(
        (track.title.as_str(), track.cover.as_deref()),
        ("secret title", Some(&[1, 2, 3][..]))
    );
    assert_eq!(
        media_calls(&test, "watch media"),
        Vec::<String>::new(),
        "only once"
    );

    change(&mut test, |s| s.overlay.now_playing.enabled = false);
    assert_eq!(media_calls(&test, "watch media"), ["watch media None"]);
    // Something that was still on the way changes nothing.
    test.controller
        .message(Message::Media(1, a_track("late")), test.now);
    test.wait(Duration::from_secs(1));
    assert_eq!(test.shared.snapshot().now_playing, NowPlaying::NotRunning);
    change(&mut test, |s| s.overlay.now_playing.enabled = true);
    assert_eq!(media_calls(&test, "watch media"), ["watch media Some(3)"]);
    test.controller
        .message(Message::Media(1, a_track("old")), test.now);
    assert_eq!(test.controller.now_playing, NowPlaying::NotRunning);
}

#[test]
fn the_mouse_is_taken_in_only_for_a_layout_that_shows_it() {
    let mut settings = Settings::default();
    settings.overlay.key_display.enabled = true;
    settings.overlay.inputs.layout = InputLayout::Mouse;
    settings.overlay.always_visible = true;
    let mut test = Test::new(settings);
    let mouse = |test: &Test| media_calls(test, "watch mouse");
    test.wait(LOOK_CLOSED);
    assert_eq!(
        mouse(&test),
        Vec::<String>::new(),
        "raw input is not stopped yet"
    );
    test.controller.message(Message::RawInputStopped, test.now);
    assert_eq!(mouse(&test), ["watch mouse Some(true)"]);

    type Edit = (fn(&mut Settings), &'static str);
    let steps: [Edit; 9] = [
        (
            |s| s.overlay.inputs.mouse_pad = false,
            "watch mouse Some(false)",
        ),
        (|s| s.overlay.inputs.wheel = false, "watch mouse None"),
        (
            |s| s.overlay.inputs.mouse_pad = true,
            "watch mouse Some(true)",
        ),
        (
            |s| s.overlay.inputs.layout = InputLayout::Keys,
            "watch mouse None",
        ),
        (
            |s| s.overlay.inputs.layout = InputLayout::Full,
            "watch mouse Some(true)",
        ),
        (|s| s.overlay.visible = false, "watch mouse None"),
        (|s| s.overlay.visible = true, "watch mouse Some(true)"),
        (
            |s| s.overlay.key_display.enabled = false,
            "watch mouse None",
        ),
        (
            |s| s.overlay.key_display.enabled = true,
            "watch mouse Some(true)",
        ),
    ];
    for (edit, call) in steps {
        change(&mut test, edit);
        assert_eq!(mouse(&test), [call]);
    }
    // Without the overlay on the screen.
    change(&mut test, |s| s.overlay.always_visible = false);
    assert_eq!(mouse(&test), Vec::<String>::new(), "the game runs");
    test.world.get().game = GameState::default();
    test.wait(LOOK_CLOSED * 2);
    assert_eq!(mouse(&test), ["watch mouse None"]);
}

#[test]
fn what_plays_is_not_in_the_test_log_or_in_debug_output() {
    let mut settings = Settings::default();
    settings.overlay.now_playing.enabled = true;
    settings
        .overlay
        .inputs
        .labels
        .0
        .insert("Quote".into(), "secretlbl".into());
    settings.general.test_log = true;
    let mut test = Test::new(settings);
    let message = Message::Media(1, a_track("secret title"));
    assert!(!format!("{message:?}").contains("secret"));
    test.controller.message(message, test.now);
    test.wait(Duration::from_secs(3));
    let snapshot = format!("{:?}", test.shared.snapshot());
    assert!(
        snapshot.contains("Track") && !snapshot.contains("secret"),
        "{snapshot}"
    );
    let fields = crate::configure::for_test_log(&test.controller.settings).to_string();
    assert!(
        !fields.contains("secret") && !fields.contains("Quote"),
        "{fields}"
    );
}
