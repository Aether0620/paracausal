//! Everything outside the controller: the packet engine, Windows and files.
//! Behind a trait, so that tests run without any of them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use limiter_core::{Command, ProviderId, Snapshot};
use limiter_macros::{Event, GunSearch, ImageArea, Input, Point, Rgb, SampleArea, SlotSearch};
use limiter_model::{
    BungieState, CrashLog, DestinyKeys, FileTarget, GameState, Gun, GunPicture, ScreenRect,
    ScriptInfo, Secret, Settings, UiCommand,
};
use limiter_net::NetEvent;
use limiter_platform::health::Health;
use limiter_platform::hotkeys::Binding;
use limiter_platform::media::MediaEvent;

use crate::map::MacroId;
use crate::test_log::TestLog;

/// An error as text for the user.
pub type Outcome<T = ()> = Result<T, String>;

/// Bungie's pictures, one for each of [`limiter_bungie::GUN_LOOKS`].
pub type GunPictures = Vec<GunPicture>;

/// Best times by activity.
pub type Bests = BTreeMap<String, Duration>;

/// What arrives at the controller from other threads. Hotkeys have a channel of
/// their own.
#[derive(Debug)]
pub enum Message {
    Ui(UiCommand),
    /// From the engine started with this number.
    Net(u64, NetEvent),
    /// The screen was read or searched for a macro.
    Sample(MacroId, Event),
    /// The user chose a file, or none.
    Picked(FileTarget, Outcome<Option<PathBuf>>),
    /// There is news from Bungie.
    Bungie(BungieState),
    /// Bungie's pictures of the guns, or why there are none.
    GunIcons(Outcome<GunPictures>),
    /// The test log cannot be written.
    TestLogFailed,
    /// From the media watcher started with this number.
    Media(u64, MediaEvent),
    /// The window no longer takes raw input, so the mouse can be asked for.
    RawInputStopped,
    /// The answer to [`World::measure_health`].
    Health(Health),
    /// Something failed in the background.
    Problem(String),
    /// Shut down.
    Quit,
}

/// A macro wants to know what is on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleRequest {
    pub owner: MacroId,
    pub id: u64,
    pub area: SampleArea,
    /// Where the game is.
    pub window: ScreenRect,
}

/// Called on the controller thread, so nothing may wait for long. Slow work is
/// done elsewhere and answered with a [`Message`].
pub trait World: Send {
    /// Starts the packet engine. Its events carry this number.
    fn start_engine(&mut self, number: u64) -> Outcome;
    fn send(&mut self, command: Command) -> Outcome;
    /// A macro may tick something of this provider within this time.
    fn prepare(&mut self, provider: ProviderId, time: Duration);
    fn engine_state(&self, provider: ProviderId) -> Option<Snapshot>;
    fn stop_engine(&mut self);

    fn press(&mut self, input: Input) -> Outcome;
    fn release(&mut self, input: Input) -> Outcome;
    fn click(&mut self, input: Input) -> Outcome;
    fn move_mouse(&mut self, to: Point) -> Outcome;
    /// Moves it like a real mouse, which turns the camera.
    fn move_mouse_by(&mut self, dx: i32, dy: i32) -> Outcome;
    fn release_all(&mut self) -> Outcome;

    /// Finds the game and its window.
    fn look(&mut self) -> GameState;
    /// Whether the game is in front at this moment.
    fn is_focused(&mut self) -> bool;
    fn focus_game(&mut self) -> Outcome;
    fn freeze(&mut self) -> Outcome;
    /// Does nothing if the game is not frozen.
    fn resume(&mut self) -> Outcome;
    /// Answered with [`Message::Sample`].
    fn sample(&mut self, request: SampleRequest);
    fn pixel(&mut self, window: ScreenRect, point: Point) -> Option<Rgb>;
    /// Copies a part of the game. Always answered with [`Message::Sample`].
    fn image(&mut self, owner: MacroId, id: u64, area: ImageArea, window: ScreenRect);
    /// Always answered with [`Message::Sample`].
    fn search(&mut self, owner: MacroId, id: u64, search: GunSearch);
    /// The same for the loadout slots.
    fn search_slots(&mut self, owner: MacroId, id: u64, search: SlotSearch);
    /// Whether Windows shows a mouse pointer. False if that is not known.
    fn cursor_showing(&mut self) -> bool;
    /// What Destiny's settings file says about its keys now.
    fn destiny_keys(&mut self) -> DestinyKeys;
    fn set_bindings(&mut self, bindings: Vec<Binding>);
    /// Starts or cancels the capture of a chord. False if there are no hotkeys.
    fn capture_keys(&mut self, on: bool) -> bool;
    fn set_input_events(&mut self, on: bool);
    /// Keys and buttons the user holds. Not those that a macro holds.
    fn held_keys(&mut self) -> Vec<String>;
    /// Starts to add up how far the user moves the mouse, from 0, or stops.
    fn watch_mouse(&mut self, on: bool);
    fn mouse_travel(&mut self) -> u32;

    /// Starts to watch what Spotify plays, with events of this number, or
    /// stops. Returns at once.
    fn watch_media(&mut self, number: Option<u64>) -> Outcome;
    /// Takes in the mouse for the inputs overlay, with its movement or only the
    /// wheel, or stops. Only once the window takes no raw input.
    fn watch_raw_mouse(&mut self, movement: Option<bool>) -> Outcome;

    /// Loads in the background. A bad file is reported with
    /// [`Message::Problem`].
    fn load_sound(&mut self, path: Option<&str>, volume: u32) -> Outcome;
    fn play_sound(&mut self) -> Outcome;

    fn scripts(&mut self) -> Outcome<Vec<ScriptInfo>>;
    fn start_script(&mut self, name: &str) -> Outcome;
    fn stop_script(&mut self, name: &str) -> Outcome;
    fn stop_scripts(&mut self);
    fn add_script(&mut self, file: &Path) -> Outcome;
    fn open_scripts(&mut self) -> Outcome;

    /// Saves soon, in the background.
    fn save_settings(&mut self, settings: &Settings);
    /// Waits until everything is saved.
    fn finish_saving(&mut self);
    fn save_bests(&mut self, bests: &Bests) -> Outcome;
    fn backups(&mut self) -> Outcome<Vec<String>>;
    fn create_backup(&mut self, settings: &Settings) -> Outcome;
    fn restore_backup(&mut self, name: &str) -> Outcome<Settings>;
    fn open_backups(&mut self) -> Outcome;
    /// Goes on with the test log of this start of the app. If that fails later,
    /// there is a [`Message::TestLogFailed`].
    fn start_test_log(&mut self) -> Outcome<TestLog>;
    fn open_test_logs(&mut self) -> Outcome;
    /// For the test log. Answered with [`Message::Health`], if at all.
    fn measure_health(&mut self);
    /// For the test log: limiter-net's own numbers, if it runs. Only for the health
    /// line, since some of them start over with each call.
    fn engine_health(&self) -> Option<serde_json::Value>;
    /// The time at this moment, for the test log.
    fn now(&self) -> Instant;
    fn crash_logs(&mut self) -> Vec<CrashLog>;

    /// The picture the user took of a gun.
    fn gun_picture(&mut self, gun: Gun) -> Outcome<Option<GunPicture>>;
    /// Bungie's pictures of the guns, if they were saved.
    fn gun_icons(&mut self) -> Option<GunPictures>;
    fn save_gun_icons(&mut self, icons: &GunPictures) -> Outcome;
    /// Asks Bungie for them. Always answered with [`Message::GunIcons`].
    fn load_gun_icons(&mut self);
    /// Saves the picture, or deletes it.
    fn save_gun_picture(&mut self, gun: Gun, picture: Option<&GunPicture>) -> Outcome;

    /// The saved Bungie API key.
    fn bungie_key(&mut self) -> Outcome<Option<Secret>>;
    /// Saves the key encrypted, or deletes it.
    fn save_bungie_key(&mut self, key: Option<&Secret>) -> Outcome;
    /// Answered with [`Message::Bungie`]. Contacts nobody before the first
    /// command with a key.
    fn bungie(&mut self, command: limiter_bungie::Command);

    /// Answered with [`Message::Picked`].
    fn pick_file(&mut self, target: FileTarget);
}
