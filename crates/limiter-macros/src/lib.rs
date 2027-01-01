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
//!    [`Event::Image`], [`Event::ImageFailed`], [`Event::GunsSeen`],
//!    [`Event::SlotsSeen`]) only to the macro that asked for it. Without an answer
//!    it waits until it gives up.
//! 6. Before dropping or replacing a running macro, call [`Macro::cancel`] and
//!    carry out what it returns. Also if an [`Action::SetModule`] fails: this is how
//!    [`Damage75`] ends when a port cannot be opened.
//! 7. Run [`GunSearch::run`] and [`SlotSearch::run`] on the thread that reads the
//!    screen, never on the one that drives the macros. The first takes about 50 ms
//!    until a look has matched and then under 10 ms, the second up to about half a
//!    second.
//! 8. Do nothing for an action that presses, clicks or moves the mouse if Destiny is
//!    not in front.
//!
//! Several macros can suspend the game. Each one's suspend and resume actions
//! are balanced, so the app should keep the game suspended while any macro
//! still wants it suspended.
//!
//! # Safety
//!
//! However a macro ends (finished, cancelled, timed out or game focus lost), it
//! resumes the game, releases held inputs and restores the modules it changed,
//! and only those. [`SmoothRelease`] and [`Damage75`] are meant to leave 7500
//! unticked. [`Damage75`] may still hold the inventory key for 30 ms after its end,
//! to close the inventory, so go on polling it. The one exception to the focus rule
//! is the game pauser in [`Throttle`]: it freezes the game until the user turns it
//! off, so the app must cancel it on shutdown.
//!
//! # What only the app can check
//!
//! - [`Damage75`], [`WishWall`], [`GroundSkate`], [`SlotFinder`], a swap and
//!   [`DialogueSkip`] must not run at the same time. Refuse the start of the later
//!   one.
//! - [`WishWall`] must not run while the game pauser or a frame limit is on.
//!
//! # Starting
//!
//! | Macro | Settings | Started with |
//! |---|---|---|
//! | [`SwapMacro`] | [`SwapProfile`] | [`Macro::start`] |
//! | [`SlotFinder`] | [`MenuTiming`] | [`Macro::start`] |
//! | [`SmoothRelease`] | [`SmoothReleaseConfig`] | [`SmoothRelease::untick`] |
//! | [`GroundSkate`] | [`GroundSkateConfig`] | [`Macro::start`] |
//! | [`WishWall`] | [`WishWallConfig`], [`Wish`], [`WishSpeed`] | [`WishWall::hotkey`] |
//! | [`Damage75`] | [`Damage75Config`], [`GunIcon`] | [`Damage75::hotkey`] |
//!
//! [`GameKeys`] holds Destiny's key bindings. The app reads them from
//! `cvars.xml` or the user's settings and passes them in with `configure`.
//!
//! [`Event::MouseMoved`] is only needed by [`WishWall`], while it runs.
//!
//! # Loadout slots
//!
//! A swap and Dialogue Skip look for the slots after the loadout key, and click only
//! once they were seen, at the middle of the slots that were seen. Nobody has to
//! capture points first.
//!
//! - Set [`SwapProfile::found`] to the saved [`FoundSlots`], whatever window they are
//!   for. They are looked at first, which is faster. It can be `None`.
//! - After a swap, Dialogue Skip or [`SlotFinder`] has ended, call its `take_found`.
//!   If there is something, save it in place of the old one: once for all profiles. It
//!   is only right for exactly one window size; the window can move.
//! - Put only points that the user captured into [`LoadoutSlot::point`], or `None`,
//!   and no defaults. They are only used if the slots cannot be told apart, but the
//!   page is open around those points. [`Capture`] is for taking them.
//! - If the page does not open, the swap ends with [`EndReason::TimedOut`], and its
//!   status text says which step failed and what was seen.
//! - [`SlotFinder`] is a test of the same search. It brings Destiny to the front by
//!   itself and does not move the mouse. Escape stops it, so send it
//!   [`Event::Input`]. [`SlotFinder::failure`] says which step failed; then keep what
//!   was saved before.
//! - [`slot_points`] is only for showing the points to the user.
//!   [`MenuTiming::loadout_presses`] and [`MenuTiming::loadout_key_gap`] are only for
//!   Quick Open.
//!
//! # Pace of a swap
//!
//! The engine reports what goes out on 30K as `limiter_core::Event::Upload`. Pass
//! it on as [`Event::Upload`], with the capture time as `at` (the time of arrival
//! will do), to **every macro, always**, also while none is running: a swap has to
//! know the connection before it starts. It comes when something changes and
//! otherwise at most once a second, so it must not depend on whether a macro
//! needs packets.
//!
//! [`SwapProfile::pace`] is the setting:
//!
//! | [`Pace`] | The next click comes |
//! |---|---|
//! | `Sent` (default) | when the game has sent the loadout, but not before `click_delay` |
//! | `Applied` | when the server has acknowledged it |
//! | `Fixed` | after `click_delay` |
//!
//! Clicks on different slots are at least 55 ms apart, whatever the click delay: the
//! pointer stays for 20 ms after a click and rests on the next slot for 35 ms.
//!
//! With [`EndOn::Swaps`], a swap that was counted at the watch point is as good as a
//! send: the next click comes, and nothing was missed.
//!
//! A click without either after 180 ms was missed. After 3 in a row, clicks stay
//! at least 130 ms apart for the rest of the run. The ending loadout is clicked up to
//! 3 times, 180 ms apart, until it is sent or its swap shows at the watch point. After
//! a send it has 500 ms to be acknowledged. The ports are released after that, or after
//! giving up; [`SwapProgress::ending`] and the last status text say which. An ending
//! that neither showed is no error. One that the server did not acknowledge ends with
//! [`EndReason::TimedOut`], and so does a run in which the watch point was looked at and
//! neither it nor 30K showed a swap. Without the watch point, a run without a recognised
//! send is no error: its text says that it could not tell.
//!
//! The last text also says how many bytes went out on 30K per click: the smallest, the
//! middle and the largest number. [`SwapMacro::bytes_per_click`] has all of them.
//!
//! With the pace of 30K, `advanced_delay` and `equip_confirm` do nothing, and
//! `ending_clicks` only matters if it is 0. [`EndOn::Sent`] counts sends on 30K, with
//! every pace. Without a 30K connection the timing is the fixed one, and the last text
//! says so. The ending loadout is still clicked up to 3 times, 180 ms apart, until its
//! swap shows at the watch point. Only [`Pace::Fixed`] uses the number in
//! `ending_clicks` and its own waits.
//!
//! # 75 Damage
//!
//! [`Damage75`] has the steps and times of preview 3. It starts with any energy weapon
//! in the slot, if Duality and Lorentz Driver are in it or beside it, and equips Duality
//! first. Only the first round looks at the screen. A step of it that does not work ends
//! the run with [`EndReason::TimedOut`] and releases everything, and its status says what
//! went wrong and what to do. Only after a lost click does it go on, and a new
//! [`Action::Status`] says so.
//!
//! Later rounds ask for no picture. They click the places of the first round and wait
//! as long as it had to look, so they do not notice a lost click. 7500 is ticked at the
//! start, and in later rounds 185 ms before the click on Lorentz Driver. It ignores
//! [`Event::Input`], so a left button that the user holds does not make it wait.
//!
//! [`Damage75Config::untick_after`] sets when 7500 unticks, from [`MIN_UNTICK_AFTER`]
//! to [`MAX_UNTICK_AFTER`] after the inventory key that closes the inventory came up.
//!
//! [`Damage75Config::duality`] and [`Damage75Config::lorentz`] have one [`GunIcon`] per
//! look (ornament), at least one each, with a picture that the user took first. An icon
//! is an official one, or such a picture: with the gun equipped and the inventory open,
//! copy [`ImageArea::EnergyIcon`] and hand the pixels to [`GunIcon::new`]. Save
//! [`GunIcon::rgb`] and load it with `GunIcon::new(96, 96, ..)`. The mouse must not be
//! on the icon while it is copied. Once a look has matched, only that one is looked for
//! until the next start.
//!
//! # Unticking 7500
//!
//! When the **user** unticks 7500 (hotkey, window or a toggle), do not switch it
//! off directly. Call [`SmoothRelease::untick`] with whether the right mouse
//! button is down and carry out what it returns; that includes unticking 7500,
//! also when the setting is off or does not apply. As always, tell the other
//! macros about it with [`Event::Module`]. The engine's own unticks (reset, time
//! limit) stay as they are.
//!
//! An [`Action::SetModule`] from a macro never goes through it. So
//! [`Damage75`], which brings its own 3074 upload hold, cannot trigger it a second
//! time. Cancel a running [`SmoothRelease`] before starting [`Damage75`], so that its
//! end does not fall into that hold.

mod capture;
mod core;
mod damage75;
mod dialogue;
mod finder;
mod grid;
mod ground_skate;
mod guns;
mod image;
mod keys;
mod load;
mod opening;
mod script;
mod sends;
mod slots;
mod smooth_release;
mod swaps;
mod throttle;
mod timers;
mod types;
mod wish_wall;
mod wishes;

pub use capture::{Capture, CaptureConfig, CaptureRequest, CaptureTarget};
pub use damage75::{Damage75, Damage75Config, MAX_UNTICK_AFTER, MIN_UNTICK_AFTER};
pub use dialogue::{DialogueConfig, DialogueSkip, DialogueTrigger};
pub use finder::{slot_points, FoundSlots, SlotFinder};
pub use grid::{SlotSearch, SlotsSeen};
pub use ground_skate::{GroundSkate, GroundSkateConfig};
pub use guns::{GunIcon, GunSearch, GunSeen, GunsSeen, IconError};
pub use image::{Area, ImageArea, ScreenImage};
pub use keys::GameKeys;
pub use load::{LoadConfig, LoadManipulation, LoadMethod};
pub use slots::default_slot_points;
pub use smooth_release::{SmoothRelease, SmoothReleaseConfig};
pub use swaps::{
    EndOn, EndingResult, LoadoutSlot, MenuTiming, Pace, SwapMacro, SwapOrder, SwapPorts,
    SwapProfile, SwapProfiles, SwapProgress, SLOT_COUNT,
};
pub use throttle::Throttle;
pub use timers::{ActivityTimer, FirstInputConfig, FirstInputState, FirstInputTimer, RunTimer};
pub use types::{
    Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Point, Port, Rgb,
    RunState, SampleArea, SizeMatch, Status, MAX_WAIT,
};
pub use wish_wall::{Wish, WishSpeed, WishWall, WishWallConfig};
