//! Messages between the UI and the app.

use crate::{
    AppWindow, Chord, FoundSlots, Gun, KeyTarget, ModuleId, PixelPoint, Secret, Settings,
    SwapProfileId, WindowReason,
};

/// Which screen pixel to capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelTarget {
    /// Click point of one loadout slot (zero-based).
    Slot { profile: SwapProfileId, slot: u8 },
    /// Click points of all slots, one after another. The app answers with a
    /// `Slot` event per point and `CaptureEnded` after the last.
    AllSlots { profile: SwapProfileId },
    /// The pixel that changes colour on a gear swap.
    WatchPoint { profile: SwapProfileId },
    /// Not a pixel, but the picture of the gun in the energy slot. The app keeps
    /// it, shows it in the snapshot and answers with `CaptureEnded`.
    GunPicture(Gun),
}

/// What a file picker is choosing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileTarget {
    WindowBackground,
    TickSound,
    BadgeIcon(ModuleId),
    CrosshairImage,
    /// A script to copy into the scripts folder. Not answered with
    /// [`AppEvent::FilePicked`]: it shows up in the script list.
    Script,
}

/// What the UI asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    /// Turn a toggle module on or off.
    SetModule {
        module: ModuleId,
        on: bool,
    },
    /// Run a one-shot module.
    TriggerModule(ModuleId),
    /// The user edited something. Always the complete, sanitised settings.
    SettingsChanged(Box<Settings>),
    /// Answer with [`AppEvent::KeyCaptured`] or [`AppEvent::CaptureEnded`].
    StartKeyCapture(KeyTarget),
    /// Answer with [`AppEvent::PixelCaptured`] or [`AppEvent::CaptureEnded`].
    StartPixelCapture(PixelTarget),
    /// Stop a key or pixel capture. No answer is needed.
    CancelCapture,
    StopSwap,
    /// Try whether the loadout slots are recognised. Shown in the snapshot, and
    /// answered with [`AppEvent::SlotsFound`] if it works.
    FindSlots,
    StopFindSlots,
    /// End the run of the run timer and keep its time.
    FinishRun,
    /// Forget the current run and start a new one.
    RestartRun,
    /// Forget the run timer's personal best.
    ClearPersonalBest,
    RunScript(String),
    StopScript(String),
    ReloadScripts,
    OpenScriptsFolder,
    /// Show a file dialog, then answer with [`AppEvent::FilePicked`].
    PickFile(FileTarget),
    ClearLog,
    ResetStats,
    /// Dismiss the error with this id.
    DismissError(u64),
    CreateBackup,
    /// Answer with [`AppEvent::SettingsReplaced`].
    RestoreBackup(String),
    OpenBackupsFolder,
    OpenTestLogsFolder,
    /// Stop the packet engine until this says otherwise or the app starts again.
    /// Answered with `traffic_paused` in the snapshot.
    PauseTraffic(bool),
    /// The user looks at 75 Damage. Get the pictures it needs, if they are
    /// missing.
    LoadGunIcons,
    /// Delete the user's own picture of a gun.
    ClearGunPicture(Gun),
    /// Use and keep this Bungie API key, or forget it.
    SetBungieKey(Option<Secret>),
    /// Look everything up at Bungie again.
    RefreshBungie,
    /// Show the details of this run, asking for them if needed. Again for one
    /// that failed: try once more. `None` when they are closed. The first player
    /// is open in a run that was not open before.
    OpenRun(Option<i64>),
    /// Show more about this player of the open run, by the place in the list.
    /// `None` when nobody is open.
    OpenPlayer(Option<usize>),
    /// One of the app's windows was really opened or closed. For the log.
    WindowChanged {
        window: AppWindow,
        opened: bool,
        reason: WindowReason,
    },
    /// The main window is in front, or no longer. Only sent for the test log.
    MainWindowFocus(bool),
    /// One of the app's windows got on the screen for the first time. Only for
    /// the test log.
    WindowShown {
        name: &'static str,
        real: Option<crate::RealWindow>,
    },
}

/// A one-off result from the app. The UI owns the settings, so it applies
/// these itself and then sends [`UiCommand::SettingsChanged`].
#[derive(Debug, Clone, PartialEq)]
pub enum AppEvent {
    KeyCaptured {
        target: KeyTarget,
        chord: Chord,
    },
    PixelCaptured {
        target: PixelTarget,
        point: PixelPoint,
    },
    /// The loadout slots were recognised, in a swap or a test.
    SlotsFound(FoundSlots),
    /// The capture finished, or was cancelled by the user or the app.
    CaptureEnded,
    FilePicked {
        target: FileTarget,
        path: String,
    },
    /// Use these settings from now on, such as after restoring a backup.
    SettingsReplaced(Box<Settings>),
    /// The crosshair bind was pressed.
    ToggleCrosshair,
    /// The test log cannot be written, so it has to be turned off.
    TestLogFailed,
    /// Close the main window.
    Quit,
}
