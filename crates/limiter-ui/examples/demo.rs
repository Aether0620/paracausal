//! The whole UI with fake data. Nothing here touches the network, the
//! keyboard or any other program.
//!
//! - `cargo run --example demo` opens the window.
//! - `cargo run --example demo -- --shots DIR` clicks through every page,
//!   saves pictures of this app's own windows to `DIR` and exits.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Event, Modifiers, PointerButton, ViewportId};
use limiter_model::*;
use limiter_ui::{Backend, Page, UiApp, Waker};

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let shots = (args.next().as_deref() == Some("--shots"))
        .then(|| PathBuf::from(args.next().expect("--shots needs a directory")));
    let backend = Arc::new(FakeApp::default());
    let mut settings = demo_settings();
    // The clicks of the tour are in page coordinates.
    settings.general.sidebar_collapsed = shots.is_some();
    eframe::run_native(
        limiter_ui::APP_NAME,
        limiter_ui::native_options(&settings),
        Box::new(move |cc| {
            let app = UiApp::new(&cc.egui_ctx, settings, backend);
            let tour = shots.map(Tour::new);
            Ok(Box::new(Demo { app, tour }))
        }),
    )
}

/// The values shown in the reference screenshots.
fn demo_settings() -> Settings {
    let mut s = Settings::default();
    let binds = [
        (ModuleId::Dl3074, "Numpad1"),
        (ModuleId::Ul3074, "Numpad2"),
        (ModuleId::SlowUl3074, "Numpad3"),
        (ModuleId::Dl27k, "Numpad4"),
        (ModuleId::Ul27k, "Numpad5"),
        (ModuleId::Block7500, "Numpad7"),
        (ModuleId::Block30k, "Numpad9"),
        (ModuleId::RateLimit30k, "Subtract"),
        (ModuleId::Reconnect30k, "F9"),
        (ModuleId::GamePause, "Slash"),
    ];
    for (module, key) in binds {
        s.set_chord(
            KeyTarget::Bind(BindAction::Module(module)),
            Chord::new([key]),
        );
    }
    let profile = &mut s.swaps.profiles[0];
    profile.bind = Chord::new(["Numpad0"]);
    profile.swap_count = 25;
    profile.advanced_delay = true;
    profile.ending_loadout = 13;
    for slot in [13, 14, 17, 18] {
        profile.slots[slot - 1] = LoadoutSlot {
            enabled: true,
            point: Some(PixelPoint {
                x: 300 + 10 * slot as i32,
                y: 400,
                color: Rgb(90, 80, 200),
            }),
        };
    }
    let o = &mut s.overlay;
    o.net_monitor.enabled = true;
    o.key_display.enabled = true;
    o.badge_position = BadgePosition::Custom;
    o.badges.scale = 0.75;
    s.crosshair.enabled = true;
    s.crosshair.color = Rgb(0xFF, 0x3B, 0x3B);
    s
}

#[derive(Default)]
struct FakeState {
    snapshot: AppSnapshot,
    events: Vec<AppEvent>,
    waker: Option<Waker>,
}

/// Stands in for the real app.
#[derive(Clone, Default)]
struct FakeApp(Arc<Mutex<FakeState>>);

impl FakeApp {
    fn update(&self, change: impl FnOnce(&mut AppSnapshot)) {
        let (waker, snapshot) = {
            let mut state = self.0.lock().unwrap();
            change(&mut state.snapshot);
            (state.waker.clone(), state.snapshot.clone())
        };
        if let Some(waker) = waker {
            waker.snapshot_changed(&snapshot);
        }
    }

    fn event(&self, event: AppEvent) {
        let waker = {
            let mut state = self.0.lock().unwrap();
            state.events.push(event);
            state.waker.clone()
        };
        if let Some(waker) = waker {
            waker.event_ready();
        }
    }

    fn later(&self, delay_ms: u64, work: impl FnOnce(&Self) + Send + 'static) {
        let app = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay_ms));
            work(&app);
        });
    }
}

impl Backend for FakeApp {
    fn snapshot(&self) -> Arc<AppSnapshot> {
        Arc::new(self.0.lock().unwrap().snapshot.clone())
    }

    fn held_keys(&self) -> Vec<String> {
        vec!["LShift".into(), "W".into(), "MouseRight".into()]
    }

    fn take_events(&self) -> Vec<AppEvent> {
        std::mem::take(&mut self.0.lock().unwrap().events)
    }

    fn set_waker(&self, waker: Waker) {
        {
            let mut state = self.0.lock().unwrap();
            state.snapshot = first_snapshot();
            state.waker = Some(waker);
        }
        // Fake traffic, twice per second.
        let app = self.clone();
        std::thread::spawn(move || {
            let mut step = 0;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                app.update(|s| traffic(s, step));
                step += 1;
            }
        });
    }

    fn send(&self, command: UiCommand) {
        match command {
            UiCommand::SettingsChanged(_) => println!("settings changed"),
            ref other => println!("{other:?}"),
        }
        match command {
            UiCommand::SetModule { module, on } => self.update(|s| {
                s.modules.insert(
                    module,
                    ModuleState {
                        active_since: on.then(Instant::now),
                        ..Default::default()
                    },
                );
            }),
            UiCommand::StartKeyCapture(target) => self.later(1000, move |app| {
                let chord = Chord::new(["LControl", "F6"]);
                app.event(AppEvent::KeyCaptured { target, chord });
            }),
            UiCommand::ClearGunPicture(gun) => self.update(|s| {
                s.guns.remove(&gun);
            }),
            UiCommand::StartPixelCapture(PixelTarget::GunPicture(gun)) => {
                self.later(1000, move |app| {
                    app.update(|s| s.guns.extend(demo_gun().map(|picture| (gun, picture))));
                    app.event(AppEvent::CaptureEnded);
                });
            }
            UiCommand::StartPixelCapture(target) => self.later(1000, move |app| {
                let point = PixelPoint {
                    x: 640,
                    y: 360,
                    color: Rgb(200, 120, 40),
                };
                app.event(AppEvent::PixelCaptured { target, point });
                app.event(AppEvent::CaptureEnded);
            }),
            UiCommand::StopSwap => self.update(|s| s.swap = None),
            UiCommand::FindSlots => {
                self.update(|s| s.slot_search = Some(search("Opening the loadout page", true)));
                self.later(2000, |app| {
                    let search_now = app.0.lock().unwrap().snapshot.slot_search.clone();
                    if search_now.is_some_and(|search| search.running) {
                        let text = "Found 12 loadout slots.";
                        app.update(|s| s.slot_search = Some(search(text, false)));
                        app.event(AppEvent::SlotsFound(demo_slots()));
                    }
                });
            }
            UiCommand::StopFindSlots => {
                self.update(|s| s.slot_search = Some(search("Search cancelled.", false)));
            }
            UiCommand::RunScript(name) => self.update(|s| set_script(s, &name, true)),
            UiCommand::StopScript(name) => self.update(|s| set_script(s, &name, false)),
            UiCommand::PauseTraffic(on) => self.update(|s| s.traffic_paused = on),
            UiCommand::ClearLog => self.update(|s| s.log = Arc::default()),
            UiCommand::ResetStats => self.update(|s| s.stats.clear()),
            UiCommand::DismissError(id) => self.update(|s| s.errors.retain(|e| e.id != id)),
            UiCommand::ClearPersonalBest => self.update(|s| s.run_best = None),
            UiCommand::SetBungieKey(key) => self.update(|s| {
                s.bungie_key = key.is_some();
                let state = key.map(|_| demo_bungie());
                s.bungie = Arc::new(state.unwrap_or_default());
            }),
            UiCommand::CreateBackup => self.update(|s| {
                let name = format!("Backup {}", s.backups.len() + 1);
                s.backups.insert(0, name);
            }),
            _ => {}
        }
    }
}

fn search(text: &str, running: bool) -> SlotSearch {
    SlotSearch {
        running,
        text: text.into(),
        failed: false,
    }
}

fn demo_slots() -> FoundSlots {
    FoundSlots {
        version: FoundSlots::VERSION,
        width: 1920,
        height: 1080,
        points: (0..12)
            .map(|n| WindowPoint {
                x: 140 + n % 2 * 96,
                y: 340 + n / 2 * 96,
            })
            .collect(),
    }
}

fn set_script(s: &mut AppSnapshot, name: &str, running: bool) {
    for script in s.scripts.iter_mut().filter(|x| x.name == name) {
        script.running = running;
    }
}

/// A made-up icon.
fn demo_gun() -> Option<GunPicture> {
    let side = GUN_PICTURE_SIZE;
    let pixels = (0..side * side).flat_map(|i| {
        let (x, y) = (i % side, i / side);
        [
            (x * 2) as u8,
            (y * 2) as u8,
            if x.abs_diff(y) < 12 { 220 } else { 60 },
        ]
    });
    GunPicture::new(&pixels.collect::<Vec<u8>>())
}

/// Made-up players and runs.
fn demo_bungie() -> BungieState {
    let ago = |secs| std::time::SystemTime::now().checked_sub(Duration::from_secs(secs));
    let players = ["Guardian", "Second", "Third"].map(|name| RunPlayer {
        name: name.into(),
        is_user: name == "Guardian",
        class: "Warlock".into(),
        completed: Some(name != "Third"),
        time_played: Some(Duration::from_secs(if name == "Third" {
            412
        } else {
            2702
        })),
        kills: Some(84),
        deaths: Some(2),
        assists: Some(31),
        precision_kills: Some(29),
        grenade_kills: Some(12),
        melee_kills: Some(7),
        // What Bungie does not say.
        super_kills: None,
        weapons: (1..=12)
            .map(|n| RunWeapon {
                hash: n,
                name: (n != 3).then(|| format!("Example weapon {n}")),
                kills: Some(30 - n),
                precision_kills: (n != 2).then_some(15 - n),
            })
            .collect(),
    });
    let run = |id, name: &str, secs, result: &str| BungieRun {
        id,
        name: Some(name.into()),
        started: ago(3600 * id as u64),
        duration: Some(Duration::from_secs(secs)),
        result: Some(result.into()),
        completed: Some(result != "Not completed"),
        kills: Some(84),
        deaths: Some(2),
        report: match id {
            30 => RunReport::Failed("Bungie has no report for this run.".into()),
            _ => RunReport::Ready(Arc::new(RunDetails {
                from_start: Some(true),
                players: players.to_vec(),
            })),
        },
    };
    BungieState {
        status: BungieStatus::Ready,
        activity: BungieActivity::In {
            name: Some("A Raid with a Long Name: Standard".into()),
            started: ago(754),
        },
        fireteam: Some(vec!["Guardian".into(), "Second".into(), "Third".into()]),
        updated: ago(4),
        history: HistoryState::Ready,
        runs: vec![
            run(1, "A Raid with a Long Name: Standard", 2710, "Completed"),
            run(5, "Control", 605, "Defeat"),
            run(30, "A Strike", 744, "Not completed"),
        ]
        .into_iter()
        .chain((31..60).map(|id| run(id, "An Older Run", 900, "Completed")))
        .collect(),
    }
}

fn first_snapshot() -> AppSnapshot {
    let now = Instant::now();
    let ago = |secs| now.checked_sub(Duration::from_secs(secs));
    let mut s = AppSnapshot {
        admin: true,
        driver: DriverState::Running,
        game: GameState {
            running: true,
            focused: true,
            in_menu: false,
            // A small area, so that the demo does not cover the screen.
            window: Some(ScreenRect {
                x: 60,
                y: 60,
                width: 1000,
                height: 600,
            }),
        },
        run_best: Some(Duration::from_millis(412_300)),
        instance: InstanceState {
            since: ago(754),
            joined_late: false,
            server: Some("203.0.113.7:30000".into()),
        },
        destiny_keys: Arc::new(DestinyKeys {
            keys: [
                (GameKey::Jump, FoundKey::Key("Space".into())),
                (GameKey::LightAttack, FoundKey::Key("MouseLeft".into())),
                (
                    GameKey::AirDive,
                    FoundKey::Unusable("mouse wheel up".into()),
                ),
                (GameKey::Kinetic, FoundKey::Key("Key1".into())),
                (GameKey::Energy, FoundKey::Key("Key2".into())),
                (GameKey::Power, FoundKey::Key("Key3".into())),
            ]
            .into(),
            problem: None,
        }),
        gun_icons: GunIcons::Ready,
        guns: demo_gun()
            .map(|picture| (Gun::Duality, picture))
            .into_iter()
            .collect(),
        bungie_key: true,
        bungie: Arc::new(demo_bungie()),
        swap: Some(SwapStatus {
            profile: SwapProfileId::Numbered(0),
            done: 12,
            total: Some(25),
        }),
        swap_result: Some(SwapResult {
            name: "Profile 1".into(),
            text: "Swap done. Swaps 25 / 25, 3.1 s. 27 clicks, 26 sent, 26 confirmed, 1 missed. \
                   Ending loadout confirmed."
                .into(),
            good: true,
        }),
        now_playing: NowPlaying::Track(Track {
            title: "Song title".into(),
            artist: "Artist".into(),
            album: String::new(),
            state: PlayState::Playing,
            position: Duration::from_secs(74),
            read_at: Instant::now(),
            length: Duration::from_secs(201),
            cover: None,
        }),
        notifications: vec![Notification {
            text: "3074 DL on".into(),
            level: Level::Success,
        }],
        errors: vec![AppError {
            id: 1,
            message: "Example error: this text comes from the app.".into(),
        }],
        scripts: ["speedhop.ahk", "start.ahk"]
            .map(|name| ScriptInfo {
                name: name.into(),
                running: name.starts_with("speed"),
            })
            .to_vec(),
        backups: vec!["2026-12-30 21.14".into(), "2026-12-28 09.02".into()],
        crash_logs: Arc::new(vec![CrashLog {
            name: "2026-12-29 18.40".into(),
            text: "Example crash log.\nthread 'main' stopped at demo.rs:1".into(),
        }]),
        ..Default::default()
    };
    s.activity_timer.running_since = ago(754);
    for (module, secs, held) in [(ModuleId::Dl3074, 12, 148), (ModuleId::GamePause, 75, 0)] {
        s.modules.insert(
            module,
            ModuleState {
                active_since: ago(secs),
                ends_at: None,
                held_packets: held,
            },
        );
    }
    for step in 0..40 {
        traffic(&mut s, step);
    }
    s
}

fn traffic(s: &mut AppSnapshot, step: u32) {
    for (i, port) in Port::ALL.into_iter().enumerate() {
        let wave = ((step as f32 * 0.4 + i as f32).sin() + 1.1) * 9_000.0;
        let idle = port == Port::P7500 && step % 4 != 0;
        let rate = PortRate {
            download: if idle { 0.0 } else { wave },
            upload: if idle { 0.0 } else { wave * 0.4 },
        };
        s.rates.insert(port, rate);
        let stats = s.stats.entry(port).or_default();
        stats.download_bytes += (rate.download / 2.0) as u64;
        stats.upload_bytes += (rate.upload / 2.0) as u64;
        stats.packets += 40;
        stats.peak = stats.peak.max(rate.download);
        if idle {
            continue;
        }
        stats.held += u64::from(port == Port::P3074);
        stats.dropped += u64::from(step % 5 == 0);
    }
    let changes = [
        (Some(Port::P3074), "3074 DL", LogChange::On, LogCause::Key),
        (Some(Port::P3074), "3074 DL", LogChange::Off, LogCause::Key),
        (Some(Port::P7500), "7500", LogChange::On, LogCause::Ui),
        (
            Some(Port::P7500),
            "7500",
            LogChange::Off,
            LogCause::Automatic,
        ),
        (Some(Port::P3074), "3074 UL", LogChange::On, LogCause::Macro),
        (
            Some(Port::P3074),
            "Reinject",
            LogChange::Used,
            LogCause::Key,
        ),
        (None, "Game Pause", LogChange::On, LogCause::Key),
    ];
    if step % 4 == 0 {
        let (port, name, change, cause) = changes[(step / 4) as usize % changes.len()];
        Arc::make_mut(&mut s.log).push(Arc::new(LogRow {
            time: format!("21:{:02}:{:02}.120", step / 120 % 60, step / 2 % 60),
            port,
            name: name.into(),
            change,
            cause,
        }));
    }
}

struct Demo {
    app: UiApp,
    tour: Option<Tour>,
}

impl eframe::App for Demo {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(tour) = &mut self.tour {
            tour.step(ui.ctx(), &mut self.app);
        }
        self.app.ui(ui, frame);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(tour) = &mut self.tour {
            input.events.retain(|e| {
                // The real mouse must not disturb the pictures.
                !matches!(
                    e,
                    Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone
                )
            });
            input.events.extend(tour.input.pop_front());
        }
    }
}

/// One picture: a page, clicks on it, and how far to scroll.
type Shot = (&'static str, Page, &'static [(f32, f32)], f32);

const SHOTS: &[Shot] = &[
    ("home", Page::Home, &[], 0.0),
    // Dismisses the error bar, which covers the page bottom.
    ("home-2", Page::Home, &[(694.0, 767.0)], 9999.0),
    ("home-3", Page::Home, &[], 420.0),
    ("modules-1", Page::Modules, &[], 0.0),
    ("modules-2", Page::Modules, &[], 700.0),
    ("modules-3", Page::Modules, &[], 9999.0),
    ("modules-4", Page::Modules, &[], 2700.0),
    ("swaps-sequence", Page::Swaps, &[], 0.0),
    ("swaps-ports", Page::Swaps, &[(285.0, 154.0)], 0.0),
    ("swaps-timing", Page::Swaps, &[(421.0, 154.0)], 0.0),
    ("swaps-advanced", Page::Swaps, &[(557.0, 154.0)], 0.0),
    (
        "swaps-skip",
        Page::Swaps,
        &[(149.0, 154.0), (343.0, 78.0)],
        0.0,
    ),
    ("keybinds-1", Page::Keybinds, &[], 0.0),
    ("keybinds-2", Page::Keybinds, &[], 9999.0),
    ("overlay-1", Page::Overlay, &[], 0.0),
    ("overlay-2", Page::Overlay, &[], 9999.0),
    ("crosshair", Page::Crosshair, &[], 0.0),
    ("crosshair-plus", Page::Crosshair, &[(351.0, 266.0)], 0.0),
    ("general", Page::General, &[], 0.0),
    ("general-2", Page::General, &[], 9999.0),
    ("log", Page::Log, &[], 0.0),
    ("log-stats", Page::Log, &[(244.0, 78.0)], 0.0),
    ("log-crashes", Page::Log, &[(352.0, 78.0)], 0.0),
    ("scripts", Page::Scripts, &[], 0.0),
    ("help", Page::Help, &[], 0.0),
];

/// Drives the window through [`SHOTS`].
struct Tour {
    dir: PathBuf,
    index: usize,
    /// Frames since the current shot started.
    frame: usize,
    input: VecDeque<Event>,
    saved: Arc<AtomicBool>,
}

impl Tour {
    fn new(dir: PathBuf) -> Self {
        std::fs::create_dir_all(&dir).expect("could not create the picture directory");
        Self {
            dir,
            index: 0,
            frame: 0,
            input: VecDeque::new(),
            saved: Arc::default(),
        }
    }

    fn step(&mut self, ctx: &egui::Context, app: &mut UiApp) {
        ctx.request_repaint();
        let Some(&(name, page, clicks, scroll)) = SHOTS.get(self.index) else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        self.frame += 1;
        match self.frame {
            1 => {
                app.open_page(page);
                for &(x, y) in clicks {
                    let button = |pressed| Event::PointerButton {
                        pos: pos2(x, y),
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    };
                    self.input.extend([
                        Event::PointerMoved(pos2(x, y)),
                        button(true),
                        button(false),
                    ]);
                }
                self.input
                    .push_back(Event::PointerMoved(pos2(400.0, 400.0)));
                if scroll > 0.0 {
                    self.input.push_back(Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -scroll),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    });
                }
                self.input
                    .push_back(Event::PointerMoved(pos2(745.0, 420.0)));
            }
            // Long enough for scrolling and toggles to finish.
            90 => {
                self.saved.store(false, Ordering::Relaxed);
                self.save(ctx, ViewportId::ROOT, name, true);
                if self.index == 0 {
                    for (window, file) in [
                        ("Module badges", "window-badges"),
                        ("Net monitor", "window-net"),
                        ("Crosshair", "window-crosshair"),
                    ] {
                        let id = ViewportId::from_hash_of(("limiter overlay", window));
                        self.save(ctx, id, file, false);
                        ctx.request_repaint_of(id);
                    }
                }
            }
            91.. if self.saved.load(Ordering::Relaxed) => {
                self.index += 1;
                self.frame = 0;
            }
            _ => {}
        }
    }

    fn save(&self, ctx: &egui::Context, viewport: ViewportId, name: &str, last: bool) {
        let path = self.dir.join(format!("{name}.png"));
        let saved = self.saved.clone();
        let callback = egui::ScreenshotCallback::new(move |image: Arc<egui::ColorImage>| {
            let [width, height] = [image.width() as u32, image.height() as u32];
            let bytes = image.pixels().iter().flat_map(|p| p.to_array()).collect();
            let picture = image::RgbaImage::from_raw(width, height, bytes);
            picture
                .expect("picture size")
                .save(&path)
                .expect("could not save the picture");
            if last {
                saved.store(true, Ordering::Relaxed);
            }
        });
        ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Screenshot(callback));
    }
}
