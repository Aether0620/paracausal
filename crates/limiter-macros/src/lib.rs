//! Macro and timer logic as pure state machines.
//!
//! Nothing here sleeps, starts threads or calls the OS. The app feeds each
//! macro [`Event`]s and the current [`Instant`](std::time::Instant), and carries
//! out the [`Action`]s it returns, in order.
//!
//! # Driving a macro
//!
//! 1. Forward events to every macro, running or not, so each one knows the
//!    current focus and module states. Send [`Event::Focus`] and one
//!    [`Event::Module`] per module once at startup. Until told otherwise a macro
//!    assumes blocks and slows are off and buffering is on.
//! 2. Call [`Macro::poll`] at [`Macro::next_deadline`]. Calling it early or late
//!    is safe.
//! 3. Do not echo a macro's own [`Action::SetModule`] back to it. Do report
//!    changes made by the user, the engine or another macro: the macro then
//!    leaves that module alone when it cleans up.
//! 4. Leave injected input out of [`Event::Input`], or macros will react to
//!    their own clicks.
//! 5. Send each answer ([`Event::PixelSample`], [`Event::BorderSample`],
//!    [`Event::Image`], [`Event::ImageFailed`], [`Event::GunsSeen`]) only to the
//!    macro that asked for it.
//! 6. Before dropping or replacing a running macro, call [`Macro::cancel`] and
//!    carry out what it returns.
//!
//! Several macros can suspend the game. Each one's suspend and resume actions
//! are balanced, so the app should keep the game suspended while any macro
//! still wants it suspended.
//!
//! # Safety
//!
//! However a macro ends (finished, cancelled, timed out or game focus lost), it
//! resumes the game, releases held inputs and restores the modules it changed,
//! and only those. [`ReleaseShot`], [`SmoothRelease`] and [`Damage75`] are meant
//! to leave 7500 unticked. [`Damage75`] may still hold the inventory key for 30 ms
//! after its end, to close the inventory, so go on polling it. The one
//! exception to the focus rule is the game pauser in
//! [`Throttle`]: it freezes the game until the user turns it off, so the app must
//! cancel it on shutdown.
//!
//! # Round 3 interface
//!
//! New actions, all answered or carried out by the app:
//!
//! | Action | What the app does |
//! |---|---|
//! | [`Action::MoveMouseBy`] | Moves the mouse by raw counts (`MOUSEEVENTF_MOVE` without `ABSOLUTE`). |
//! | [`Action::PressIfUp`] | Presses, unless the user holds that key or button. Then the later [`Action::Release`] is ignored as well. |
//! | [`Action::RequestImage`] | Copies [`ImageArea::area`] of the game window and answers with [`Event::Image`] or [`Event::ImageFailed`]. |
//! | [`Action::SearchImage`] | Calls [`GunSearch::run`] on a background thread and answers with [`Event::GunsSeen`]. |
//!
//! Treat the first two like [`Action::Press`]: do nothing if Destiny is not in
//! front. [`Event`] is no longer `Copy`, because of the picture.
//!
//! New events besides those answers: [`Event::MouseMoved`], the user's own mouse
//! movement. Only [`WishWall`] needs it, while it runs, along with
//! [`Event::Input`] for Escape.
//!
//! New macros and their settings:
//!
//! | Macro | Settings | Started with |
//! |---|---|---|
//! | [`SmoothRelease`] | [`SmoothReleaseConfig`] | [`SmoothRelease::untick`] |
//! | [`GroundSkate`] | [`GroundSkateConfig`] | [`Macro::start`] |
//! | [`WishWall`] | [`WishWallConfig`], [`Wish`], [`WishSpeed`] | [`WishWall::hotkey`] |
//! | [`Damage75`] | [`Damage75Config`], [`GunIcon`] | [`Damage75::hotkey`] |
//!
//! [`GameKeys`] holds Destiny's key bindings. The app reads them from
//! `cvars.xml` or the user's settings and passes them in with `configure`.
//!
//! [`GunIcon`] is a picture of a gun that the user takes from their own screen:
//! with the gun equipped and the inventory open, copy
//! [`ImageArea::EnergyIcon`] and hand the pixels to [`GunIcon::new`]. Save
//! [`GunIcon::rgb`] and load it with `GunIcon::new(96, 96, ..)`. The mouse must
//! not be on the icon while it is copied.
//!
//! ## Unticking 7500
//!
//! When the **user** unticks 7500 (hotkey, window or a toggle), do not switch it
//! off directly. Call [`SmoothRelease::untick`] with whether the right mouse
//! button is down and carry out what it returns; that includes unticking 7500,
//! also when the setting is off or does not apply. As always, tell the other
//! macros about it with [`Event::Module`], and the engine's own unticks (reset,
//! time limit) stay as they are.
//!
//! An [`Action::SetModule`] from a macro never goes through it. So
//! [`ReleaseShot`], [`ShotSync`] and [`Damage75`], which bring their own 3074
//! upload hold, cannot trigger it a second time. Cancel a running
//! [`SmoothRelease`] before starting [`ReleaseShot`] or [`Damage75`], so that its
//! end does not fall into their hold.
//!
//! ## Only the app can check
//!
//! - [`Damage75`], [`WishWall`], [`GroundSkate`], a swap and [`DialogueSkip`] must
//!   not run at the same time. Refuse the start of the later one.
//! - [`WishWall`] must not run while the game pauser or a frame limit is on.
//! - If [`Action::SetModule`] fails, call [`Macro::cancel`], as before. This is how
//!   [`Damage75`] ends when a port cannot be opened.
//!
//! ## Changed
//!
//! - `ThrottleConfig` is gone. The game pauser has no settings; delete the
//!   import.
//! - limiter-core: `Config::Infinite30k` is gone. Infinite 30K now closes the TCP
//!   window for 15 s, then lets three outgoing packets through with an open one,
//!   then closes it for 14 s, and so on. Nothing is held and there is nothing to
//!   set, so the hold and release settings can go.
//! - limiter-core: defaults are now 13 s for `Config::Timed30k`, and 11 s, 3 s and
//!   7 s for `Config::Deploy30k`. Settings that the app sends still win.

mod capture;
mod core;
mod damage75;
mod dialogue;
mod drip_flush;
mod ground_skate;
mod guns;
mod image;
mod keys;
mod load;
mod release_shot;
mod script;
mod shot_sync;
mod slots;
mod smooth_release;
mod swaps;
mod throttle;
mod timers;
mod types;
mod wish_wall;
mod wishes;

pub use capture::{Capture, CaptureConfig, CaptureRequest, CaptureTarget};
pub use damage75::{Damage75, Damage75Config};
pub use dialogue::{DialogueConfig, DialogueSkip, DialogueTrigger};
pub use drip_flush::{DripFlush, DripFlushConfig};
pub use ground_skate::{GroundSkate, GroundSkateConfig};
pub use guns::{GunIcon, GunSearch, GunSeen, GunsSeen, IconError};
pub use image::{Area, ImageArea, ScreenImage};
pub use keys::GameKeys;
pub use load::{LoadConfig, LoadManipulation, LoadMethod};
pub use release_shot::{ReleaseShot, ReleaseShotConfig};
pub use shot_sync::{ShotSync, ShotSyncConfig};
pub use slots::default_slot_points;
pub use smooth_release::{SmoothRelease, SmoothReleaseConfig};
pub use swaps::{
    EndOn, LoadoutSlot, MenuTiming, SwapMacro, SwapOrder, SwapPorts, SwapProfile, SwapProfiles,
    SwapProgress, SLOT_COUNT,
};
pub use throttle::Throttle;
pub use timers::{
    ActivityTimer, FirstInputConfig, FirstInputState, FirstInputTimer, RunResult, RunTimer,
};
pub use types::{
    Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Point, Port, Rgb,
    RunState, SampleArea, SizeMatch, Sound, Status, MAX_WAIT,
};
pub use wish_wall::{Wish, WishSpeed, WishWall, WishWallConfig};
