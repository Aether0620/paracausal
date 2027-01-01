//! The real [`World`]: the WinDivert engine, Windows and files.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{never, unbounded, Receiver, Sender};
use limiter_bungie::{load_gun_icons, WinHttp, Worker};
use limiter_core::{Command, ProviderId, Snapshot};
use limiter_macros::{
    Event, GunSearch, ImageArea, Input, Point, Rgb, SampleArea, ScreenImage, SlotSearch, SlotsSeen,
};
use limiter_model::{
    CrashLog, DestinyKeys, FileTarget, FoundKey, GameKey, GameState, Gun, GunPicture, ScreenRect,
    ScriptInfo, Secret, Settings,
};
use limiter_net::Limiter;
use limiter_platform::ahk::ScriptFolder;
use limiter_platform::destiny_keys::{self, Bound};
use limiter_platform::game::{self, GameError, GameProcess};
use limiter_platform::health;
use limiter_platform::hotkeys::{Binding, HotkeyEvent, HotkeyManager};
use limiter_platform::input::InputSender;
use limiter_platform::media::MediaWatcher;
use limiter_platform::sound::{Sound, SoundPlayer};
use limiter_platform::suspend::{GameSuspender, SuspendGuard};
use limiter_platform::{dialog, screen};

use crate::backend::Shared;
use crate::map::{self, MacroId};
use crate::storage::Storage;
use crate::test_log::{self, TestLog};
use crate::world::{Bests, GunPictures, Message, Outcome, SampleRequest, World};

/// How often to search all processes for the game.
const SEARCH_GAP: Duration = Duration::from_secs(2);

pub struct WindowsWorld {
    messages: Sender<Message>,
    /// `WinDivert.dll`.
    dll: PathBuf,
    limiter: Option<Limiter>,
    input: InputSender,
    game: Option<GameProcess>,
    searched: Option<Instant>,
    suspender: Option<GameSuspender>,
    frozen: Option<SuspendGuard>,
    screen: Option<Sender<ScreenJob>>,
    hotkeys: Option<HotkeyManager>,
    shared: Arc<Shared>,
    media: Option<Detached<MediaWatcher>>,
    sound: Option<SoundPlayer>,
    scripts_folder: PathBuf,
    scripts: Option<ScriptFolder>,
    storage: Storage,
    /// Only exists once there has been a key.
    bungie: Option<Worker>,
    /// File name of the test log, once it was turned on.
    test_log: Option<String>,
}

impl WindowsWorld {
    /// Starts the parts that other things wait for. What fails is returned as
    /// text, and the rest works without it.
    pub fn start(
        messages: Sender<Message>,
        dll: PathBuf,
        storage: Storage,
        shared: Arc<Shared>,
    ) -> (Self, Receiver<HotkeyEvent>, Vec<String>) {
        let mut problems = Vec::new();
        let (hotkeys, events) = match HotkeyManager::start(game::is_game_focused) {
            Ok((manager, events)) => (Some(manager), events),
            Err(error) => {
                problems.push(format!("Hotkeys do not work: {error}."));
                (None, never())
            }
        };
        if let Some(hotkeys) = &hotkeys {
            let _ = shared.held.set(hotkeys.held_keys());
            let changed = shared.clone();
            hotkeys.on_held_change(move || changed.keys_changed());
        }
        let suspender = match GameSuspender::new() {
            Ok(suspender) => Some(suspender),
            Err(error) => {
                problems.push(format!("Game Pause does not work: {error}."));
                None
            }
        };
        let screen = match start_screen_reader(messages.clone()) {
            Ok(screen) => Some(screen),
            Err(error) => {
                problems.push(format!("Macros cannot read the screen: {error}."));
                None
            }
        };
        let world = Self {
            messages,
            dll,
            limiter: None,
            input: InputSender::new(),
            game: None,
            searched: None,
            suspender,
            frozen: None,
            screen,
            hotkeys,
            shared,
            media: None,
            sound: None,
            scripts_folder: storage.scripts(),
            scripts: None,
            storage,
            bungie: None,
            test_log: None,
        };
        (world, events, problems)
    }

    fn script_folder(&mut self) -> Outcome<&mut ScriptFolder> {
        if self.scripts.is_none() {
            let folder = ScriptFolder::new(self.scripts_folder.clone()).map_err(text)?;
            self.scripts = Some(folder);
        }
        self.scripts.as_mut().ok_or_else(String::new)
    }

    /// Whether the game runs. Only searches for it now and then.
    fn find(&mut self) -> Option<u32> {
        let known = self.game.as_ref().map(GameProcess::is_running);
        if known == Some(Some(false)) {
            self.game = None;
        }
        let search_due = self.searched.is_none_or(|at| at.elapsed() >= SEARCH_GAP);
        if known != Some(Some(true)) && search_due {
            self.searched = Some(Instant::now());
            self.game = GameProcess::find().ok();
        }
        self.game.as_ref().map(GameProcess::pid)
    }
}

/// Drops what it holds on a thread of its own, for things that may take seconds
/// to stop, such as the media watcher.
struct Detached<T: Send + 'static>(Option<T>);

impl<T: Send + 'static> Detached<T> {
    fn new(held: T) -> Self {
        Self(Some(held))
    }
}

impl<T: Send + 'static> Drop for Detached<T> {
    fn drop(&mut self) {
        if let Some(held) = self.0.take() {
            // If no thread can be started, it is dropped here after all.
            let dropper = std::thread::Builder::new().name("dropper".into());
            let _ = dropper.spawn(move || drop(held));
        }
    }
}

fn text(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    match letters.next() {
        Some(first) if !text.ends_with('.') => {
            format!("{}{}.", first.to_uppercase(), letters.as_str())
        }
        _ => text,
    }
}

/// Runs something slow that ends with a message.
fn in_background(
    messages: &Sender<Message>,
    name: &str,
    job: impl FnOnce() -> Message + Send + 'static,
    failed: impl FnOnce(String) -> Message,
) {
    let sender = messages.clone();
    let result = thread::Builder::new().name(name.into()).spawn(move || {
        let _ = sender.send(job());
    });
    if let Err(error) = result {
        let _ = messages.send(failed(error.to_string()));
    }
}

fn open_folder(folder: &Path) -> Outcome {
    std::fs::create_dir_all(folder).map_err(text)?;
    std::process::Command::new("explorer.exe")
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(text)
}

// ---- Reading the screen ----

/// Work for the thread that reads the screen.
enum ScreenJob {
    Sample(SampleRequest),
    Image {
        owner: MacroId,
        id: u64,
        area: ImageArea,
        window: ScreenRect,
    },
    Search {
        owner: MacroId,
        id: u64,
        search: GunSearch,
    },
    SearchSlots {
        owner: MacroId,
        id: u64,
        search: SlotSearch,
    },
}

/// Reads the screen on its own thread, since one read can take as long as a
/// frame of the monitor.
fn start_screen_reader(messages: Sender<Message>) -> std::io::Result<Sender<ScreenJob>> {
    let (jobs, queue) = unbounded();
    thread::Builder::new()
        .name("screen reader".into())
        .spawn(move || {
            while let Ok(first) = queue.recv() {
                let mut samples = Vec::new();
                let mut answers = Vec::new();
                for job in std::iter::once(first).chain(queue.try_iter()) {
                    match job {
                        ScreenJob::Sample(request) => samples.push(request),
                        ScreenJob::Image {
                            owner,
                            id,
                            area,
                            window,
                        } => answers.push((owner, copy_image(id, area, window))),
                        ScreenJob::Search { owner, id, search } => {
                            let seen = or_default(|| search.run());
                            answers.push((owner, Event::GunsSeen { id, seen }));
                        }
                        ScreenJob::SearchSlots { owner, id, search } => {
                            answers.push((owner, slots_seen(id, || search.run())));
                        }
                    }
                }
                for request in newest(samples) {
                    let event = answer(&request, &mut read_screen);
                    answers.extend(event.map(|event| (request.owner, event)));
                }
                for (owner, event) in answers {
                    if messages.send(Message::Sample(owner, event)).is_err() {
                        return;
                    }
                }
            }
        })?;
    Ok(jobs)
}

/// The work goes over everything in a picture. Should it panic, only this one
/// answer is empty: all macros need this thread.
fn or_default<T: Default>(work: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_default()
}

/// The same for the loadout slots, except that a failure has an answer of its
/// own, which ends the search.
fn slots_seen(id: u64, work: impl FnOnce() -> SlotsSeen) -> Event {
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(seen) => Event::SlotsSeen { id, seen },
        Err(_) => Event::ImageFailed { id },
    }
}

fn copy_image(id: u64, area: ImageArea, window: ScreenRect) -> Event {
    let game = map::macro_area(window);
    let copy = || {
        let area = area.area(game)?;
        let picture = screen::region(map::screen_rect(window), map::area_rect(area)?).ok()?;
        ScreenImage::new(area, game, picture.rgb)
    };
    match copy() {
        Some(image) => Event::Image {
            id,
            image: Arc::new(image),
        },
        None => Event::ImageFailed { id },
    }
}

/// Only the last request of a macro for the same area, so that a slow screen
/// cannot build up a queue. In the order of the last requests.
fn newest(all: Vec<SampleRequest>) -> Vec<SampleRequest> {
    let mut last: HashMap<(MacroId, SampleArea), (usize, SampleRequest)> = HashMap::new();
    for (order, request) in all.into_iter().enumerate() {
        last.insert((request.owner, request.area), (order, request));
    }
    let mut requests: Vec<_> = last.into_values().collect();
    requests.sort_by_key(|(order, _)| *order);
    requests.into_iter().map(|(_, request)| request).collect()
}

enum Read<'a> {
    Average,
    Points(&'a [(i32, i32)]),
}

/// Colours of the points that could be read. One colour for the average.
fn read_screen(window: ScreenRect, what: Read<'_>) -> Vec<Rgb> {
    let window = map::screen_rect(window);
    let colors = match what {
        Read::Average => screen::average_color(window).map(|color| vec![Some(color)]),
        Read::Points(points) => screen::pixels(window, points),
    };
    let colors = colors.unwrap_or_default().into_iter().flatten();
    colors.map(map::macro_color).collect()
}

/// Reads what a macro asked for. `None` if that is not possible.
fn answer(
    request: &SampleRequest,
    read: &mut dyn FnMut(ScreenRect, Read<'_>) -> Vec<Rgb>,
) -> Option<Event> {
    let SampleRequest {
        id, area, window, ..
    } = *request;
    let width = i32::try_from(window.width).unwrap_or(i32::MAX);
    let height = i32::try_from(window.height).unwrap_or(i32::MAX);
    let mut points = |points: &[Point]| {
        let points: Vec<_> = points.iter().map(|p| (p.x, p.y)).collect();
        read(window, Read::Points(&points))
    };
    let count = |colors: Vec<Rgb>, matches: fn(Rgb) -> bool| {
        let matching = colors.into_iter().filter(|color| matches(*color)).count();
        // Also when nothing could be read: the macro then asks again.
        Some(Event::BorderSample {
            id,
            white: u32::try_from(matching).unwrap_or(u32::MAX),
        })
    };
    let colors = match area {
        SampleArea::Inventory => {
            // The layout is that of a screen, which the game fills.
            let bar = SampleArea::inventory_points(width, height).map(|p| Point {
                x: p.x.saturating_add(window.x),
                y: p.y.saturating_add(window.y),
            });
            return count(points(&bar), Rgb::is_inventory_grey);
        }
        SampleArea::SlotBorder(_) => return count(points(&area.points(height)), Rgb::is_white),
        SampleArea::Pixel(_) | SampleArea::SlotCenter(_) => points(&area.points(height)),
        SampleArea::GameWindow => read(window, Read::Average),
    };
    Some(Event::PixelSample {
        id,
        color: mean(&colors)?,
    })
}

fn mean(colors: &[Rgb]) -> Option<Rgb> {
    let number = u32::try_from(colors.len()).ok().filter(|n| *n > 0)?;
    let channel = |of: fn(&Rgb) -> u8| {
        let sum: u32 = colors.iter().map(|color| u32::from(of(color))).sum();
        u8::try_from(sum / number).unwrap_or(u8::MAX)
    };
    Some(Rgb {
        r: channel(|c| c.r),
        g: channel(|c| c.g),
        b: channel(|c| c.b),
    })
}

// ---- The world ----

impl World for WindowsWorld {
    fn start_engine(&mut self, number: u64) -> Outcome {
        let limiter = Limiter::start(&self.dll).map_err(|error| error.to_string())?;
        let events = limiter.subscribe();
        let messages = self.messages.clone();
        // Ends when the engine stops, since that closes the channel.
        thread::Builder::new()
            .name("engine events".into())
            .spawn(move || {
                for event in events {
                    if messages.send(Message::Net(number, event)).is_err() {
                        return;
                    }
                }
            })
            .map_err(text)?;
        self.limiter = Some(limiter);
        Ok(())
    }

    fn send(&mut self, command: Command) -> Outcome {
        match &self.limiter {
            Some(limiter) => limiter.send(command).map_err(|error| error.to_string()),
            None => Err("The packet driver is not running.".into()),
        }
    }

    fn prepare(&mut self, provider: ProviderId, time: Duration) {
        if let Some(limiter) = &self.limiter {
            // If it fails, so does the tick, and that is reported.
            let _ = limiter.prepare(provider, time);
        }
    }

    fn engine_state(&self, provider: ProviderId) -> Option<Snapshot> {
        self.limiter.as_ref()?.snapshot(provider).ok()
    }

    fn stop_engine(&mut self) {
        if let Some(limiter) = self.limiter.take() {
            limiter.stop();
        }
    }

    fn press(&mut self, input: Input) -> Outcome {
        self.input.press(map::key(input)).map_err(text)
    }

    fn release(&mut self, input: Input) -> Outcome {
        self.input.release(map::key(input)).map_err(text)
    }

    fn click(&mut self, input: Input) -> Outcome {
        self.input.tap(map::key(input)).map_err(text)
    }

    fn move_mouse(&mut self, to: Point) -> Outcome {
        self.input.move_to(to.x, to.y).map_err(text)
    }

    fn move_mouse_by(&mut self, dx: i32, dy: i32) -> Outcome {
        self.input.move_by(dx, dy).map_err(text)
    }

    fn release_all(&mut self) -> Outcome {
        self.input.release_all().map_err(text)
    }

    fn look(&mut self) -> GameState {
        let Some(pid) = self.find() else {
            return GameState::default();
        };
        GameState {
            running: true,
            focused: game::is_focused(pid),
            // The controller asks for this separately.
            in_menu: false,
            window: game::window_rect(pid).ok().map(map::rect),
        }
    }

    fn is_focused(&mut self) -> bool {
        game::is_game_focused()
    }

    fn focus_game(&mut self) -> Outcome {
        let pid = self.find().ok_or_else(|| text(GameError::NotRunning))?;
        game::bring_to_front(pid).map_err(text)
    }

    fn freeze(&mut self) -> Outcome {
        if self.frozen.is_some() {
            return Ok(());
        }
        if self.suspender.is_none() {
            self.suspender = Some(GameSuspender::new().map_err(text)?);
        }
        let Some(suspender) = &self.suspender else {
            return Err(text(GameError::NotRunning));
        };
        self.frozen = Some(suspender.suspend().map_err(text)?);
        Ok(())
    }

    fn resume(&mut self) -> Outcome {
        match self.frozen.take().map(SuspendGuard::resume) {
            // Closing the game also ends the freeze.
            None | Some(Ok(()) | Err(GameError::Exited)) => Ok(()),
            Some(Err(error)) => Err(text(error)),
        }
    }

    fn sample(&mut self, request: SampleRequest) {
        if let Some(screen) = &self.screen {
            let _ = screen.send(ScreenJob::Sample(request));
        }
    }

    fn image(&mut self, owner: MacroId, id: u64, area: ImageArea, window: ScreenRect) {
        let job = ScreenJob::Image {
            owner,
            id,
            area,
            window,
        };
        let sent = self.screen.as_ref().map(|screen| screen.send(job));
        if !matches!(sent, Some(Ok(()))) {
            let failed = Message::Sample(owner, Event::ImageFailed { id });
            let _ = self.messages.send(failed);
        }
    }

    fn search(&mut self, owner: MacroId, id: u64, search: GunSearch) {
        let job = ScreenJob::Search { owner, id, search };
        let sent = self.screen.as_ref().map(|screen| screen.send(job));
        if !matches!(sent, Some(Ok(()))) {
            // Nothing was seen.
            let seen = limiter_macros::GunsSeen::default();
            let nothing = Message::Sample(owner, Event::GunsSeen { id, seen });
            let _ = self.messages.send(nothing);
        }
    }

    fn search_slots(&mut self, owner: MacroId, id: u64, search: SlotSearch) {
        let job = ScreenJob::SearchSlots { owner, id, search };
        let sent = self.screen.as_ref().map(|screen| screen.send(job));
        if !matches!(sent, Some(Ok(()))) {
            let failed = Message::Sample(owner, Event::ImageFailed { id });
            let _ = self.messages.send(failed);
        }
    }

    fn cursor_showing(&mut self) -> bool {
        game::is_cursor_showing()
    }

    fn destiny_keys(&mut self) -> DestinyKeys {
        let path = destiny_keys::default_path();
        let read = path.map_or(Err(destiny_keys::KeysError::Missing), |path| {
            destiny_keys::read(&path)
        });
        found_keys(&read)
    }

    fn pixel(&mut self, window: ScreenRect, point: Point) -> Option<Rgb> {
        let color = screen::pixel(map::screen_rect(window), point.x, point.y);
        color.ok().map(map::macro_color)
    }

    fn set_bindings(&mut self, bindings: Vec<Binding>) {
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.set_bindings(bindings);
        }
    }

    fn capture_keys(&mut self, on: bool) -> bool {
        match &self.hotkeys {
            Some(hotkeys) if on => hotkeys.start_capture(),
            Some(hotkeys) => hotkeys.cancel_capture(),
            None => return false,
        }
        true
    }

    fn set_input_events(&mut self, on: bool) {
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.set_input_events(on);
        }
    }

    fn held_keys(&mut self) -> Vec<String> {
        self.shared.held_keys()
    }

    fn watch_mouse(&mut self, on: bool) {
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.watch_mouse(on);
        }
    }

    fn mouse_travel(&mut self) -> u32 {
        self.hotkeys.as_ref().map_or(0, HotkeyManager::mouse_travel)
    }

    fn watch_media(&mut self, number: Option<u64>) -> Outcome {
        self.media = None;
        if let Some(number) = number {
            let messages = self.messages.clone();
            let watcher = MediaWatcher::start(move |event| {
                let _ = messages.send(Message::Media(number, event));
            });
            self.media = Some(Detached::new(watcher.map_err(text)?));
        }
        Ok(())
    }

    fn watch_raw_mouse(&mut self, movement: Option<bool>) -> Outcome {
        self.shared.watch_raw_mouse(movement).map_err(text)
    }

    fn load_sound(&mut self, path: Option<&str>, volume: u32) -> Outcome {
        if self.sound.is_none() && path.is_some() {
            let messages = self.messages.clone();
            let failed = move |error| {
                let _ = messages.send(Message::Problem(text(error)));
            };
            self.sound = Some(SoundPlayer::start(failed).map_err(text)?);
        }
        if let Some(player) = &self.sound {
            player.load(path.map(Path::new), volume);
        }
        Ok(())
    }

    fn play_sound(&mut self) -> Outcome {
        let sound = self.sound.as_ref().and_then(SoundPlayer::sound);
        sound.as_ref().map_or(Ok(()), Sound::play).map_err(text)
    }

    fn scripts(&mut self) -> Outcome<Vec<ScriptInfo>> {
        let scripts = self.script_folder()?.list().map_err(text)?.into_iter();
        let info = |script: limiter_platform::ahk::Script| ScriptInfo {
            name: script.name,
            running: script.running,
        };
        Ok(scripts.map(info).collect())
    }

    fn start_script(&mut self, name: &str) -> Outcome {
        self.script_folder()?.start(name).map_err(text)
    }

    fn stop_script(&mut self, name: &str) -> Outcome {
        self.script_folder()?.stop(name).map_err(text)
    }

    fn stop_scripts(&mut self) {
        if let Some(scripts) = &mut self.scripts {
            scripts.stop_all();
        }
    }

    fn add_script(&mut self, file: &Path) -> Outcome {
        self.script_folder()?.add(file).map(|_| ()).map_err(text)
    }

    fn open_scripts(&mut self) -> Outcome {
        open_folder(&self.scripts_folder)
    }

    fn save_settings(&mut self, settings: &Settings) {
        self.storage.save_settings(settings);
    }

    fn finish_saving(&mut self) {
        self.storage.finish();
    }

    fn save_bests(&mut self, bests: &Bests) -> Outcome {
        self.storage.save_bests(bests).map_err(text)
    }

    fn backups(&mut self) -> Outcome<Vec<String>> {
        self.storage.backups().list().map_err(text)
    }

    fn create_backup(&mut self, settings: &Settings) -> Outcome {
        let created = self.storage.backups().create(settings);
        created.map(|_| ()).map_err(text)
    }

    fn restore_backup(&mut self, name: &str) -> Outcome<Settings> {
        self.storage.backups().restore(name).map_err(text)
    }

    fn open_backups(&mut self) -> Outcome {
        open_folder(self.storage.backups().folder())
    }

    fn start_test_log(&mut self) -> Outcome<TestLog> {
        let name = self
            .test_log
            .get_or_insert_with(|| test_log::file_name(limiter_platform::system::local_time()));
        let path = self.storage.test_logs().join(name);
        let messages = self.messages.clone();
        let failed = move || {
            let _ = messages.send(Message::TestLogFailed);
        };
        TestLog::start(path, failed).map_err(text)
    }

    fn open_test_logs(&mut self) -> Outcome {
        open_folder(&self.storage.test_logs())
    }

    fn measure_health(&mut self) {
        let messages = self.messages.clone();
        // Too slow for the controller. Without the thread there is no line.
        let _ = thread::Builder::new().name("health".into()).spawn(move || {
            let _ = messages.send(Message::Health(health::measure()));
        });
    }

    fn engine_health(&self) -> Option<serde_json::Value> {
        let limiter = self.limiter.as_ref()?;
        let ports = ProviderId::ALL.into_iter();
        let ports = ports.filter_map(|p| Some((map::port(p), limiter.health(p).ok()?)));
        Some(crate::health::engine(ports))
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn crash_logs(&mut self) -> Vec<CrashLog> {
        self.storage.crash_logs()
    }

    fn gun_picture(&mut self, gun: Gun) -> Outcome<Option<GunPicture>> {
        self.storage.gun_picture(gun)
    }

    fn save_gun_picture(&mut self, gun: Gun, picture: Option<&GunPicture>) -> Outcome {
        let saved = self.storage.save_gun_picture(gun, picture);
        saved.map_err(|error| {
            let gun = gun.label();
            format!("The picture of {gun} could not be changed: {error}.")
        })
    }

    fn gun_icons(&mut self) -> Option<GunPictures> {
        self.storage.gun_icons()
    }

    fn save_gun_icons(&mut self, icons: &GunPictures) -> Outcome {
        let saved = self.storage.save_gun_icons(icons);
        saved.map_err(|error| format!("The pictures of the guns could not be saved: {error}."))
    }

    fn load_gun_icons(&mut self) {
        let load = || {
            let result = catch_unwind(|| load_gun_icons(&mut WinHttp::new()));
            let result = result.unwrap_or_else(|_| Err("they could not be read".into()));
            Message::GunIcons(result)
        };
        in_background(&self.messages, "gun icons", load, |error| {
            Message::GunIcons(Err(error))
        });
    }

    fn bungie_key(&mut self) -> Outcome<Option<Secret>> {
        self.storage.bungie_key()
    }

    fn save_bungie_key(&mut self, key: Option<&Secret>) -> Outcome {
        self.storage.save_bungie_key(key)
    }

    fn bungie(&mut self, command: limiter_bungie::Command) {
        use limiter_bungie::Command::Account;
        if self.bungie.is_none() && matches!(command, Account { key: Some(_), .. }) {
            let messages = self.messages.clone();
            let started = Worker::start(Box::new(WinHttp::new()), move |state| {
                let _ = messages.send(Message::Bungie(state));
            });
            match started {
                Ok(worker) => self.bungie = Some(worker),
                Err(error) => {
                    let problem = format!("Nothing can be looked up at Bungie: {error}.");
                    let _ = self.messages.send(Message::Problem(problem));
                }
            }
        }
        if let Some(worker) = &self.bungie {
            worker.send(command);
        }
    }

    fn pick_file(&mut self, target: FileTarget) {
        let (title, kind) = map::dialog(target);
        in_background(
            &self.messages,
            "file dialog",
            move || {
                Message::Picked(
                    target,
                    dialog::open_file(title, kind).map_err(|e| e.message()),
                )
            },
            |error| Message::Picked(target, Err(error)),
        );
    }
}

fn found_keys(read: &Result<destiny_keys::DestinyKeys, destiny_keys::KeysError>) -> DestinyKeys {
    let file = match read {
        Ok(file) => file,
        Err(error) => {
            return DestinyKeys {
                problem: Some(text(error)),
                ..DestinyKeys::default()
            }
        }
    };
    let found = GameKey::ALL.into_iter().filter_map(|key| {
        let found = match file.get(map::destiny_name(key)?)? {
            Bound::Key(key) => FoundKey::Key(key.name().into_owned()),
            Bound::Unusable(name) => FoundKey::Unusable(name.clone()),
        };
        Some((key, found))
    });
    DestinyKeys {
        keys: found.collect(),
        problem: None,
    }
}

/// Where the WinDivert files belong: a folder next to the program.
pub fn windivert_dll() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let folder = exe.parent().unwrap_or(Path::new(""));
    folder.join("windivert").join("WinDivert.dll")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: ScreenRect = ScreenRect {
        x: 1000,
        y: 0,
        width: 1920,
        height: 1080,
    };
    const GREY: Rgb = Rgb {
        r: 60,
        g: 62,
        b: 64,
    };
    const WHITE: Rgb = Rgb {
        r: 250,
        g: 250,
        b: 250,
    };

    #[test]
    fn a_failed_search_finds_nothing_and_goes_on() {
        let failed: limiter_macros::GunsSeen = or_default(|| panic!("on purpose"));
        assert_eq!(failed, limiter_macros::GunsSeen::default());
        assert_eq!(or_default(|| 7), 7);
        let failed = slots_seen(5, || panic!("on purpose"));
        assert_eq!(failed, Event::ImageFailed { id: 5 });
    }

    fn request(id: u64, area: SampleArea) -> SampleRequest {
        SampleRequest {
            owner: MacroId::Swap,
            id,
            area,
            window: WINDOW,
        }
    }

    #[test]
    fn the_inventory_is_looked_for_inside_the_game() {
        let mut seen = Vec::new();
        let mut read = |_: ScreenRect, what: Read<'_>| {
            if let Read::Points(points) = what {
                seen = points.to_vec();
            }
            let mut colors = vec![GREY; 6];
            colors.extend([WHITE; 4]);
            colors
        };
        let event = answer(&request(5, SampleArea::Inventory), &mut read);
        assert_eq!(event, Some(Event::BorderSample { id: 5, white: 6 }));
        assert_eq!(seen.len(), 10);
        assert_eq!(seen[0], (1000 + 192, 1042));
    }

    #[test]
    fn a_failed_read_still_answers_borders_but_invents_no_colour() {
        let point = Point { x: 1200, y: 300 };
        let mut nothing = |_: ScreenRect, _: Read<'_>| Vec::new();
        for area in [SampleArea::Inventory, SampleArea::SlotBorder(point)] {
            let event = answer(&request(1, area), &mut nothing);
            assert_eq!(event, Some(Event::BorderSample { id: 1, white: 0 }));
        }
        for area in [
            SampleArea::Pixel(point),
            SampleArea::SlotCenter(point),
            SampleArea::GameWindow,
        ] {
            assert_eq!(answer(&request(1, area), &mut nothing), None);
        }
    }

    #[test]
    fn colours_are_averaged_and_white_is_counted() {
        let point = Point { x: 1200, y: 300 };
        let black = Rgb { r: 0, g: 0, b: 0 };
        let mut read = |_: ScreenRect, _: Read<'_>| vec![WHITE, black];
        let event = answer(&request(2, SampleArea::SlotCenter(point)), &mut read);
        let color = Rgb {
            r: 125,
            g: 125,
            b: 125,
        };
        assert_eq!(event, Some(Event::PixelSample { id: 2, color }));
        let event = answer(&request(3, SampleArea::SlotBorder(point)), &mut read);
        assert_eq!(event, Some(Event::BorderSample { id: 3, white: 1 }));
    }

    #[test]
    fn a_slow_screen_builds_up_no_queue() {
        let point = SampleArea::Pixel(Point { x: 1, y: 1 });
        let all = vec![
            request(1, SampleArea::Inventory),
            request(2, point),
            request(3, SampleArea::Inventory),
            request(4, point),
        ];
        let left = newest(all);
        assert_eq!(left.iter().map(|r| r.id).collect::<Vec<_>>(), [3, 4]);
    }

    #[test]
    fn destinys_keys_are_read_from_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cvars.xml");
        let missing = found_keys(&destiny_keys::read(&path));
        assert!(missing.keys.is_empty());
        let problem = missing.problem.unwrap();
        assert_eq!(problem, "Destiny's settings file was not found.");
        std::fs::write(
            &path,
            "<body><namespace name=\"key bindings\">\
             <cvar name=\"heavy_weapon\" value=\"3!mouse wheel down\" />\
             <cvar name=\"air_move\" value=\"mouse wheel up!unused\" />\
             <cvar name=\"reload\" value=\"unused!unused\" />\
             <cvar name=\"melee\" value=\"c!unused\" /></namespace></body>",
        )
        .unwrap();
        let found = found_keys(&destiny_keys::read(&path));
        assert_eq!(found.problem, None);
        let expected = [
            (
                GameKey::AirDive,
                FoundKey::Unusable("mouse wheel up".into()),
            ),
            (GameKey::Power, FoundKey::Key("Key3".into())),
        ];
        assert_eq!(found.keys, expected.into());
    }

    #[test]
    fn a_window_without_pixels_still_gets_an_answer() {
        let window = ScreenRect { width: 0, ..WINDOW };
        for area in [
            ImageArea::EnergySlot,
            ImageArea::EnergyGuns,
            ImageArea::EnergyIcon,
        ] {
            assert_eq!(copy_image(4, area, window), Event::ImageFailed { id: 4 });
        }
    }

    #[test]
    fn errors_read_like_sentences() {
        assert_eq!(text(GameError::NotRunning), "The game is not running.");
        assert_eq!(text("Done."), "Done.");
    }

    #[test]
    fn a_missing_driver_file_gives_a_readable_message() {
        let error = Limiter::start(Path::new("Z:\\nowhere\\WinDivert.dll"));
        let message = error.err().unwrap().to_string();
        assert!(message.contains("WinDivert.dll was not found"), "{message}");
        assert!(windivert_dll().ends_with("windivert\\WinDivert.dll"));
    }

    #[test]
    fn a_watcher_is_dropped_on_a_thread_of_its_own() {
        struct Slow(Sender<std::thread::ThreadId>);
        impl Drop for Slow {
            fn drop(&mut self) {
                std::thread::sleep(Duration::from_millis(300));
                let _ = self.0.send(std::thread::current().id());
            }
        }
        let (dropped, received) = unbounded();
        let began = std::time::Instant::now();
        drop(Detached::new(Slow(dropped)));
        assert!(began.elapsed() < Duration::from_millis(200));
        let thread = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(thread, std::thread::current().id());
    }
}
