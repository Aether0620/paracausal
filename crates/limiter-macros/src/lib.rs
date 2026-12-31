//! Macro and timer logic as pure state machines.
//!
//! # Round 5 interface
//!
//! Loadouts are found on the screen by themselves in every swap, and guns are
//! recognised by a list of looks. Where this differs from round 4 below, this
//! counts.
//!
//! ## What breaks
//!
//! Only [`Damage75Config`]: `duality` and `lorentz` are now `Vec<GunIcon>`, one
//! entry per look (ornament). At least one each. Put a picture that the user took
//! first. No `enum` has a new variant that the app matches on.
//!
//! ## Loadouts
//!
//! A swap and Dialogue Skip now look for the loadout slots after the loadout key,
//! and click only once they were seen, at the middle of the slots that were seen.
//! Nobody has to capture points or search first.
//!
//! 1. These macros now send [`Action::RequestImage`] with [`ImageArea::Loadouts`]
//!    and [`Action::SearchSlots`], and wait for [`Event::Image`] (or
//!    [`Event::ImageFailed`]) and [`Event::SlotsSeen`], just like [`SlotFinder`].
//!    They also send [`Action::RequestSample`] with [`SampleArea::Inventory`]. Send
//!    the answers to the macro that asked. Without them a swap ends after 5 to
//!    6 s without a click.
//! 2. Set [`SwapProfile::found`] to the saved [`FoundSlots`], whatever window they
//!    are for. They are looked at first, which is faster. It can be `None`.
//! 3. After a swap or Dialogue Skip has ended, call [`SwapMacro::take_found`] or
//!    [`DialogueSkip::take_found`]. If there is something, save it in place of the
//!    old one.
//! 4. Put only points that the user captured into [`LoadoutSlot::point`], or
//!    `None`: no longer those from [`slot_points`], and no defaults. They are only
//!    used if the slots cannot be told apart, but the page is open around those
//!    points. A slot without a point is no longer an error.
//! 5. [`SlotFinder`] no longer moves the mouse and needs no
//!    [`Event::MouseMoved`]. It is a test of the same search.
//!    The mark that the page is open is gone from [`FoundSlots`] and [`MenuTiming`].
//!    [`MenuTiming::loadout_presses`] and [`MenuTiming::loadout_key_gap`] are only
//!    for Quick Open.
//! 6. If the page does not open, the swap ends with [`EndReason::TimedOut`], and
//!    its status text says which step failed and what was seen.
//!
//! [`ImageArea::Loadouts`] is now larger: from the left edge of the window to 1000
//! of 2560 reference pixels.
//!
//! ## 75 Damage
//!
//! It can start with any gun in the energy slot, and equips Duality first. A round
//! counts once the slot shows Lorentz Driver after the shot. 7500 is only ticked once
//! Duality is equipped, Lorentz Driver was found and the mouse rests on it, 35 ms before
//! the click, and not while it looks at the screen or waits for the left button before
//! that click. A start unticks 7500 if the user had ticked it. After a failed step it
//! releases the ports and starts again from Duality by itself, with a new
//! [`Action::Status`] ("try 2 of 5"). After 5 failures in a row it ends with
//! [`EndReason::TimedOut`] and says at which step, and for a gun that was not found
//! also its best similarity.
//!
//! [`Damage75`] reacts to the left mouse button that the user holds, so send it
//! [`Event::Input`] while it runs. Without that it works, but does not wait for the
//! button, and a click that is lost costs a try.
//!
//! [`Damage75Config::untick_after`] sets when 7500 unticks, from [`MIN_UNTICK_AFTER`]
//! to [`MAX_UNTICK_AFTER`] after the inventory key that closes the inventory came up.
//!
//! The matcher looks at shapes now and leaves out what the game draws over an icon,
//! so the official 96x96 icons work. Once a look has matched, only that one is
//! looked for until something fails. A search takes about 50 ms the first time
//! and then under 10 ms.
//!
//! # Round 4 interface
//!
//! Finding the loadout slots ([`SlotFinder`]) and swapping at the pace of the 30K
//! connection ([`Pace`]).
//!
//! ## What breaks
//!
//! Only two `match`es without a `_` arm:
//!
//! - [`Action`] has a new variant, [`Action::SearchSlots`].
//! - `limiter_core::Event` has a new variant, `Upload`.
//!
//! Everything else is new, or a new field in a struct that has a `Default`:
//! [`SwapProfile::pace`], and in [`SwapProgress`] `acknowledged`, `missed`, `paced`
//! and `ending`.
//!
//! `SwapProfile::sent_match` is gone, and with it the settings `sent_size` and
//! `sent_tolerance`: loadouts are recognised on 30K.
//!
//! ## Pace of a swap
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
//! | `Fixed` | after `click_delay`, as before |
//!
//! Clicks on different slots are at least 55 ms apart, whatever the click delay: the
//! pointer stays for 20 ms after a click and rests on the next slot for 35 ms.
//!
//! With [`EndOn::Swaps`], a swap that was counted at the watch point is as good as a
//! send: the next click comes, and nothing was missed.
//!
//! A click without either after 180 ms was missed. After 3 in a row, clicks stay
//! at least 130 ms apart for the rest of the run. The ending loadout is clicked
//! every 60 ms until it is sent, for up to 400 ms, and then has 500 ms to be
//! acknowledged. The ports are released after that, or after giving up; `ending`
//! and the last status text say which. An ending whose send was not recognised is no
//! error. One that the server did not acknowledge ends with [`EndReason::TimedOut`], and
//! so does a run in which the watch point was looked at and neither it nor 30K showed a
//! swap. Without the watch point, a run without a recognised send is no error: its text
//! says that it could not tell.
//!
//! The last text also says how many bytes went out on 30K per click: the smallest, the
//! middle and the largest number.
//!
//! With the pace of 30K, `advanced_delay` and `equip_confirm` do nothing, and
//! `ending_clicks` only matters if it is 0. [`EndOn::Sent`] now counts sends on
//! 30K, with every pace. Without a 30K connection the timing is the fixed one, and
//! the last text says so.
//!
//! ## Finding the slots
//!
//! 1. Make a [`SlotFinder`] with the same [`MenuTiming`] as for a swap, and start
//!    it like any macro. It brings Destiny to the front by itself. Refuse the
//!    start while a swap or another macro that uses the mouse or keys is running,
//!    and the other way round.
//! 2. Carry out [`Action::SearchSlots`] like [`Action::SearchImage`]: call
//!    [`SlotSearch::run`] on the thread that reads the screen, never on the one that
//!    drives the macros, and answer with [`Event::SlotsSeen`]. It takes up to about
//!    half a second.
//! 3. It asks for [`ImageArea::Loadouts`], which is larger than the other parts and
//!    as high as the window. Copy it with the same kind of capture as always.
//! 4. While it runs, send it [`Event::Input`]. Escape stops it.
//! 5. When it ends, [`SlotFinder::take_found`] has the result, or
//!    [`SlotFinder::failure`] says which step failed. On a failure keep what was
//!    saved before.
//!
//! Save [`FoundSlots`] once for all profiles. All its fields are numbers. It is
//! only right for exactly one window size; the window can move. [`slot_points`] is
//! only for showing the points to the user.
//!
//! [`Capture`] stays as it is, for when the search does not work.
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
//!    [`Event::SlotsSeen`]) only to the macro that asked for it.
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
//! and only those. [`SmoothRelease`] and [`Damage75`] are meant to leave 7500
//! unticked. [`Damage75`] may still hold the inventory key for 30 ms after its end,
//! to close the inventory, so go on polling it. The one exception to the focus rule
//! is the game pauser in [`Throttle`]: it freezes the game until the user turns it
//! off, so the app must cancel it on shutdown.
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
//! [`GunIcon`] is an official icon, or a picture that the user takes from their own
//! screen:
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
//! [`Damage75`], which brings its own 3074 upload hold, cannot trigger it a second
//! time. Cancel a running [`SmoothRelease`] before starting [`Damage75`], so that its
//! end does not fall into that hold.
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
