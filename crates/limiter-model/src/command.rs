//! Messages between the UI and the app.

use crate::{
    Chord, FoundSlots, Gun, KeyTarget, ModuleId, PixelPoint, Secret, Settings, SwapProfileId,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimerId {
    Activity,
    Run,
    FirstInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimerAction {
    /// Wait for the first input, then start. First input timer only.
    Arm,
    /// Pause if running, resume if paused.
    TogglePause,
    /// First input timer: back to zero. Run timer: start a new run.
    Reset,
    /// End the run and keep its time. Run timer only.
    Finish,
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
    RunSwap(SwapProfileId),
    StopSwap,
    /// Try whether the loadout slots are recognised. Shown in the snapshot, and
    /// answered with [`AppEvent::SlotsFound`] if it works.
    FindSlots,
    StopFindSlots,
    Timer {
        timer: TimerId,
        action: TimerAction,
    },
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
    /// Close the main window.
    Quit,
}
