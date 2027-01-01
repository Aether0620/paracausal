//! Loadout swap macro.
//!
//! Holds the chosen ports, opens the loadouts menu and finds the slots on it
//! ([`Opening`]), clicks through loadouts until the end condition, finishes on the
//! ending loadout, closes the inventory and then releases the ports.
//!
//! What the game sends on 30K sets the pace, see [`Pace`]. Without a 30K
//! connection it clicks at a fixed rate, but the ending loadout as with one.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::finder::FoundSlots;
use crate::opening::{Opened, Opening};
use crate::sends::Sends;
use crate::types::{
    after, Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Point, Port,
    Rgb, SampleArea, Status,
};

/// Loadout slots per profile, numbered 1 to 20.
pub const SLOT_COUNT: usize = 20;

/// Smallest delay between clicks or samples, so a zero setting cannot spin.
const MIN_STEP: Duration = Duration::from_millis(1);

const LEFT_BUTTON: Input = Input::Mouse(MouseButton::Left);

/// The game takes a click where it last saw the pointer, up to a frame ago. A click in
/// the same moment as a move can land outside the loadout page, and that closes it. So
/// the pointer rests on a slot this long before the press. Longer before the first
/// press of a run, as the pointer comes from anywhere.
const FIRST_REST: Duration = Duration::from_millis(80);
const REST: Duration = Duration::from_millis(35);
/// The pointer stays this long after the button came up, or the game could take that
/// click at the next slot. One frame at 60 per second.
const STAY: Duration = Duration::from_millis(20);

/// Hover confirm: white border points that have to appear, and the time limit.
const HOVER_POINTS: u32 = 4;
const HOVER_LIMIT: Duration = Duration::from_millis(60);
/// Equip confirm: brightness gain that counts as the flash, shortest time
/// between clicks, and the time limit.
const FLASH: u8 = 35;
const RECLICK: Duration = Duration::from_millis(15);
const EQUIP_LIMIT: Duration = Duration::from_millis(300);
/// Pace: a click without a send after this long was missed. After so many in a
/// row, clicks stay at least this far apart.
const SEND_LIMIT: Duration = Duration::from_millis(180);
const MISSES: u32 = 3;
const SLOW_DELAY: Duration = Duration::from_millis(130);
/// Longest wait for the server to acknowledge a loadout.
const APPLY_LIMIT: Duration = Duration::from_millis(500);
/// Most clicks on the ending loadout. After each it waits [`SEND_LIMIT`] for the swap to
/// show. The game plays a sound for every click, so they must not come in a burst.
const ENDING_CLICKS: u32 = 3;
/// A swap shows at the watch point this much later than the slowest one that was
/// certain, or its click did nothing. And the limit as long as none was certain.
const LATER: Duration = Duration::from_millis(80);
const LATE: Duration = Duration::from_millis(500);
/// Fixed timing: waits before each of the ending clicks, in ms. Further ones use the last.
const ENDING_WAITS: [u64; 8] = [200, 50, 50, 10, 10, 10, 10, 10];

/// One loadout slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadoutSlot {
    /// Included when the order is [`SwapOrder::Slots`].
    pub enabled: bool,
    /// Where the user said the slot is. Only used if the slots on the page cannot be
    /// told apart, but the page is open around the points. Never a guess.
    pub point: Option<Point>,
}

/// Which loadouts are clicked, and in what order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwapOrder {
    /// Enabled slots from lowest to highest.
    Slots,
    /// Exactly these slot numbers (1-20); repeats are allowed.
    Custom(Vec<u8>),
}

/// When the sequence stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndOn {
    /// After this many colour changes at the watch point. Gives up after
    /// `count` x [`SwapProfile::safety_per_swap`].
    Swaps {
        /// Confirmed swaps to do.
        count: u32,
    },
    /// After a fixed time.
    Time {
        /// How long to keep clicking.
        duration: Duration,
    },
    /// Once the game has sent this many loadouts on 30K, or when the time is up.
    /// With [`Pace::Applied`] only those count that the server acknowledged.
    Sent {
        /// Loadouts to send.
        count: u32,
        /// Time limit ("At most").
        at_most: Duration,
    },
}

/// What the next click waits for.
///
/// The game sends each loadout on 30K. All but `Fixed` need a 30K connection when
/// the clicking begins, or they work like `Fixed` and say so at the end. Only the
/// ending loadout is clicked as with a connection, see [`SwapProfile::ending_clicks`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pace {
    /// Until the game has sent the loadout, but at least
    /// [`SwapProfile::click_delay`]. A swap that was counted at the watch point is
    /// enough as well. After 180 ms without either, the click was missed. After 3
    /// misses in a row, clicks stay at least 130 ms apart.
    #[default]
    Sent,
    /// The same, and then until the server has acknowledged it, for up to 500 ms.
    Applied,
    /// Only [`SwapProfile::click_delay`].
    Fixed,
}

/// How the ending loadout went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndingResult {
    /// The game sent it and the server acknowledged it.
    Confirmed,
    /// No send was recognised, but the swap showed at the watch point.
    Seen,
    /// Clicked 3 times, but no send was recognised and no swap was seen. That is no
    /// error: it may have been on already, or the send looked different.
    NotSent,
    /// The game sent it, but the server did not acknowledge it within 500 ms.
    NotConfirmed,
    /// Clicked with [`Pace::Fixed`], which does not check it. Or there was no 30K
    /// connection, and no swap was seen at the watch point.
    Unknown,
}

/// Ports held during the swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapPorts {
    /// "3074": block 3074 upload.
    pub up_3074: bool,
    /// "27K": block 27K upload.
    pub up_27k: bool,
    /// "3074 DL": block 3074 download.
    pub down_3074: bool,
    /// Block 27K download.
    pub down_27k: bool,
    /// Turn buffering off on the held ports for the swap, so blocked packets
    /// are dropped instead of replayed.
    pub auto_disable_buffering: bool,
    /// How long uploads stay held after the sequence ends.
    pub untick_delay: Duration,
    /// How much longer downloads stay held after that.
    pub down_extra_delay: Duration,
}

impl Default for SwapPorts {
    fn default() -> Self {
        Self {
            up_3074: true,
            up_27k: false,
            down_3074: false,
            down_27k: false,
            auto_disable_buffering: false,
            untick_delay: Duration::from_millis(500),
            down_extra_delay: Duration::ZERO,
        }
    }
}

impl SwapPorts {
    fn held(&self) -> impl Iterator<Item = (Port, Direction)> {
        [
            (self.up_3074, Port::P3074, Direction::Up),
            (self.up_27k, Port::P27K, Direction::Up),
            (self.down_3074, Port::P3074, Direction::Down),
            (self.down_27k, Port::P27K, Direction::Down),
        ]
        .into_iter()
        .filter(|(on, ..)| *on)
        .map(|(_, port, direction)| (port, direction))
    }
}

/// Keys and waits for opening the loadouts menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuTiming {
    /// Destiny's inventory key.
    pub inventory_key: Input,
    /// Destiny's key for opening loadouts from the inventory.
    pub loadout_key: Input,
    /// How many times BobLimt presses the loadout key. A swap presses it once, and
    /// again only while the page is not open.
    pub loadout_presses: u8,
    /// How long each key is held, but at least 70 ms.
    pub key_hold: Duration,
    /// Wait after each of `loadout_presses`.
    pub loadout_key_gap: Duration,
    /// How long to look for the open inventory before it goes on without having
    /// seen it. `None` = 600 ms, as a swap does.
    pub inventory_watch: Option<Duration>,
    /// Shortest wait after the inventory was seen to open.
    pub inventory_settle: Duration,
    /// Shortest wait after the loadout key, before the first click. At least 400 ms if
    /// the key had to be pressed again.
    pub loadout_settle: Duration,
}

impl MenuTiming {
    /// How long a key is held at least: the game may only look once per frame, and
    /// this is two frames at 30 per second.
    const SHORTEST: Duration = Duration::from_millis(70);

    /// How long a key of the menu is held.
    pub(crate) fn hold(&self) -> Duration {
        self.key_hold.max(Self::SHORTEST)
    }
}

impl Default for MenuTiming {
    fn default() -> Self {
        Self {
            inventory_key: Input::Key(0x70), // F1
            loadout_key: Input::Key(0x25),   // Left arrow
            loadout_presses: 5,
            key_hold: Duration::ZERO,
            loadout_key_gap: Duration::from_millis(15),
            inventory_watch: None,
            inventory_settle: Duration::from_millis(100),
            loadout_settle: Duration::from_millis(150),
        }
    }
}

/// Settings for one swap sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapProfile {
    /// Slots 1-20, at index 0-19.
    pub slots: [LoadoutSlot; SLOT_COUNT],
    /// Where the slots were the last time, from [`SwapMacro::take_found`] or
    /// [`SlotFinder::take_found`](crate::SlotFinder::take_found). Looked at first.
    pub found: Option<FoundSlots>,
    /// Click order.
    pub order: SwapOrder,
    /// When to stop.
    pub end_on: EndOn,
    /// What the next click waits for.
    pub pace: Pace,
    /// Time between clicks. The shortest one, unless the pace is fixed. Clicks on
    /// different slots are at least 55 ms apart.
    pub click_delay: Duration,
    /// How long the button is held down for each click.
    pub click_hold: Duration,
    /// Move to a slot and wait up to 60 ms for its border to turn white before
    /// clicking. Not used for the ending clicks.
    pub hover_confirm: bool,
    /// Click again until the slot flashes white, for up to 300 ms. Only with the
    /// fixed timing, and not for the ending clicks.
    pub equip_confirm: bool,
    /// Before each click, wait for the previous swap to show at the watch point.
    /// Only with the fixed timing.
    pub advanced_delay: bool,
    /// Longest extra wait for `advanced_delay`.
    pub advanced_delay_cap: Duration,
    /// Send live "done / target" status text.
    pub swap_counter: bool,
    /// A pixel that changes colour when gear swaps.
    pub watch_point: Option<Point>,
    /// Channel difference that counts as a colour change.
    pub watch_tolerance: u8,
    /// Time between reads of the watch point.
    pub watch_interval: Duration,
    /// Time allowed per swap before [`EndOn::Swaps`] gives up.
    pub safety_per_swap: Duration,
    /// Slot to finish on, or `None`.
    pub ending_loadout: Option<u8>,
    /// Clicks on the ending loadout after the sequence, or 0 for none. They have
    /// their own waits. The number is only for [`Pace::Fixed`]. Otherwise it clicks up
    /// to 3 times, 180 ms apart, until the loadout is sent or, with [`EndOn::Swaps`],
    /// its swap shows at the watch point. After a send it waits up to 500 ms for the
    /// server. Without a 30K connection only the watch point can end it sooner.
    pub ending_clicks: u32,
    /// With [`EndOn::Swaps`], keep the last counted swap for the ending loadout.
    /// Unless the pace is [`Pace::Fixed`], it counts once the server acknowledged it or
    /// it showed at the watch point.
    pub reserve_ending: bool,
    /// Press the inventory key when done.
    pub close_inventory: bool,
    /// Ports to hold.
    pub ports: SwapPorts,
    /// Menu keys and waits.
    pub menu: MenuTiming,
}

impl Default for SwapProfile {
    fn default() -> Self {
        Self {
            slots: [LoadoutSlot::default(); SLOT_COUNT],
            found: None,
            order: SwapOrder::Slots,
            end_on: EndOn::Time {
                duration: Duration::from_millis(2000),
            },
            pace: Pace::Sent,
            click_delay: Duration::from_millis(25),
            click_hold: Duration::ZERO,
            hover_confirm: false,
            equip_confirm: false,
            advanced_delay: true,
            advanced_delay_cap: Duration::from_millis(50),
            swap_counter: true,
            watch_point: None,
            watch_tolerance: 12,
            watch_interval: Duration::from_millis(10),
            safety_per_swap: Duration::from_millis(500),
            ending_loadout: Some(1),
            ending_clicks: 8,
            reserve_ending: true,
            close_inventory: false,
            ports: SwapPorts::default(),
            menu: MenuTiming::default(),
        }
    }
}

impl SwapProfile {
    /// The same profile with no ports held. The Skip profile never holds ports.
    pub fn without_ports(mut self) -> Self {
        self.ports = SwapPorts {
            up_3074: false,
            up_27k: false,
            down_3074: false,
            down_27k: false,
            auto_disable_buffering: false,
            untick_delay: Duration::ZERO,
            down_extra_delay: Duration::ZERO,
        };
        self
    }

    /// Checks the settings. The error is text for the user.
    pub fn validate(&self) -> Result<(), String> {
        let order = self.click_order();
        if order.is_empty() {
            return Err("Pick at least one loadout to cycle.".into());
        }
        for &slot in order.iter().chain(&self.ending_loadout) {
            if !(1..=SLOT_COUNT).contains(&usize::from(slot)) {
                return Err(format!("Loadout {slot} does not exist. Use 1 to 20."));
            }
        }
        match self.end_on {
            EndOn::Swaps { count } => {
                if self.watch_point.is_none() {
                    return Err("Capture a watch point to count swaps.".into());
                }
                if count == 0 {
                    return Err("Set a swap count above 0.".into());
                }
            }
            EndOn::Sent { count: 0, .. } => return Err("Set a sent count above 0.".into()),
            EndOn::Sent { .. } | EndOn::Time { .. } => {}
        }
        if let Some(ending) = self.reserved_ending() {
            if order.iter().all(|slot| *slot == ending) {
                return Err("Pick a loadout besides the ending one.".into());
            }
        }
        Ok(())
    }

    fn click_order(&self) -> Vec<u8> {
        match &self.order {
            SwapOrder::Custom(order) => order.clone(),
            SwapOrder::Slots => (1..)
                .zip(&self.slots)
                .filter(|(_, slot)| slot.enabled)
                .map(|(number, _)| number)
                .collect(),
        }
    }

    /// The ending loadout, if the last counted swap is reserved for it.
    fn reserved_ending(&self) -> Option<u8> {
        match self.end_on {
            EndOn::Swaps { .. } if self.reserve_ending => self.ending_loadout,
            _ => None,
        }
    }
}

/// The five swap profiles plus the Skip profile used by Dialogue Skip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwapProfiles {
    /// Profiles 1-5.
    pub profiles: [SwapProfile; 5],
    /// The Skip profile.
    pub skip: SwapProfile,
}

/// Live numbers for the swap counter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SwapProgress {
    /// Clicks made on loadouts.
    pub clicks: u32,
    /// Colour changes seen at the watch point.
    pub confirmed: u32,
    /// Loadouts the game has sent.
    pub sent: u32,
    /// How many of those the server has acknowledged.
    pub acknowledged: u32,
    /// Clicks without a recognised send or a counted swap. Always 0 with the fixed
    /// timing.
    pub missed: u32,
    /// Whether 30K sets the pace. False before the first click, with
    /// [`Pace::Fixed`] and without a 30K connection.
    pub paced: bool,
    /// How the ending loadout went. `None` until then, or if there is none.
    pub ending: Option<EndingResult>,
    /// Target for `confirmed` or `sent`, if there is one.
    pub target: Option<u32>,
    /// Time spent clicking.
    pub elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    /// See [`SwapMacro::opening`].
    Opening,
    /// The page did not open, and the inventory key is down to close the menu.
    GiveUp {
        until: Instant,
    },
    Clicking {
        next: Instant,
    },
    EndingClicks {
        left: u32,
        next: Instant,
    },
    /// Clicking the ending loadout until it is confirmed, `clicks` times so far.
    Ending {
        clicks: u32,
        next: Instant,
    },
    CloseDown {
        until: Instant,
    },
    HoldUploads {
        until: Instant,
    },
    HoldDownloads {
        until: Instant,
    },
}

/// What a click is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Nothing,
    /// The pointer is on its way to a slot, or on it.
    Hover {
        point: Point,
        /// White border points before the pointer moved there.
        before: Option<u32>,
        sample: Option<u64>,
        sample_at: Instant,
        until: Instant,
    },
    /// The button is down.
    Down {
        point: Point,
        until: Instant,
    },
    /// Clicked, and watching for the flash.
    Equip {
        point: Point,
        before: Option<u8>,
        sample: Option<u64>,
        sample_at: Instant,
        click_at: Instant,
        until: Instant,
    },
}

/// What came of the last click, judging by 30K and the watch point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// Nothing was clicked yet.
    NoClick,
    Waiting,
    Sent {
        number: u64,
        at: Instant,
    },
    Acknowledged,
    /// No send was recognised, but the watch point showed the swap.
    Counted,
    Missed,
}

/// Where the pointer was put, and from when on the button may go down there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pointer {
    point: Point,
    ready: Instant,
}

/// Runs one [`SwapProfile`].
#[derive(Debug)]
pub struct SwapMacro {
    core: Core,
    profile: SwapProfile,
    order: Vec<u8>,
    step: Step,
    opening: Option<Opening>,
    /// Where to click for each slot, once the page is open.
    points: Vec<Option<Point>>,
    /// Slots that were not known before this run.
    found: Option<FoundSlots>,
    /// Why nothing was clicked.
    problem: Option<String>,
    pending: Pending,
    /// `None` before the first slot of a run.
    pointer: Option<Pointer>,
    /// When the button last came up.
    button_up: Option<Instant>,
    position: usize,
    clicks: u32,
    /// Whether a click was made that has to show at the watch point, if there is one. The
    /// ending loadout can be on already, so its own steps do not count.
    clicked_regular: bool,
    confirmed: u32,
    sent: u32,
    /// Clicking the reserved ending loadout.
    on_ending: bool,
    ending_clicks: u32,
    changed_since_click: bool,
    last_color: Option<Rgb>,
    /// When the colour last changed.
    changed_at: Option<Instant>,
    /// Regular clicks whose swap has not shown at the watch point.
    unseen: VecDeque<Instant>,
    /// The longest from a click to its swap at the watch point, of those where no other
    /// click was open.
    shows_after: Option<Duration>,
    /// Samples from this id on were asked for after the first ending click.
    ending_from: Option<u64>,
    /// The swap to the ending loadout has shown.
    ending_seen: bool,
    next_sample: Option<Instant>,
    clicking_since: Option<Instant>,
    clicking_until: Option<Instant>,
    elapsed: Duration,
    timed_out: bool,
    sends: Sends,
    /// Whether there was a 30K connection when the clicking began.
    connected: bool,
    answer: Answer,
    /// The slot of the click that comes next or is being made, and of the last
    /// one.
    aimed_at: Option<u8>,
    clicked_slot: Option<u8>,
    first_click: Option<Instant>,
    /// When the button last went down, and up.
    pressed_at: Option<Instant>,
    clicked_at: Option<Instant>,
    /// Sent in this run and not acknowledged yet.
    unacknowledged: Vec<u64>,
    acknowledged: u32,
    missed: u32,
    missed_in_a_row: u32,
    /// Whether the click before the last one was missed.
    missed_before: bool,
    /// Samples from this id on were asked for after the last click.
    after_click: u64,
    /// When the clicks were pressed whose swap was counted before a send. Theirs can
    /// still come, and is not one for a later click.
    owed: VecDeque<Instant>,
    /// Bytes sent for each click. Without the last one until the run has ended.
    per_click: Vec<u64>,
    /// Enough misses to keep clicks further apart.
    slow: bool,
    ending: Option<EndingResult>,
}

impl SwapMacro {
    /// Creates an idle macro.
    pub fn new(profile: SwapProfile) -> Self {
        Self::with_core(profile, Core::new())
    }

    /// For use inside another macro.
    pub(crate) fn nested(profile: SwapProfile) -> Self {
        Self::with_core(profile, Core::with_first_sample(1 << 32))
    }

    fn with_core(profile: SwapProfile, core: Core) -> Self {
        Self {
            core,
            profile,
            order: Vec::new(),
            step: Step::Idle,
            opening: None,
            points: Vec::new(),
            found: None,
            problem: None,
            pending: Pending::Nothing,
            pointer: None,
            button_up: None,
            position: 0,
            clicks: 0,
            clicked_regular: false,
            confirmed: 0,
            sent: 0,
            on_ending: false,
            ending_clicks: 0,
            changed_since_click: false,
            last_color: None,
            changed_at: None,
            unseen: VecDeque::new(),
            shows_after: None,
            ending_from: None,
            ending_seen: false,
            next_sample: None,
            clicking_since: None,
            clicking_until: None,
            elapsed: Duration::ZERO,
            timed_out: false,
            sends: Sends::default(),
            connected: false,
            answer: Answer::NoClick,
            aimed_at: None,
            clicked_slot: None,
            first_click: None,
            pressed_at: None,
            clicked_at: None,
            unacknowledged: Vec::new(),
            acknowledged: 0,
            missed: 0,
            missed_in_a_row: 0,
            missed_before: false,
            after_click: 0,
            owed: VecDeque::new(),
            per_click: Vec::new(),
            slow: false,
            ending: None,
        }
    }

    /// Current settings.
    pub fn profile(&self) -> &SwapProfile {
        &self.profile
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn set_profile(&mut self, profile: SwapProfile) -> bool {
        if self.core.running() {
            return false;
        }
        self.profile = profile;
        true
    }

    /// Removes and returns the slots that the last run found, if they are not the ones
    /// in [`SwapProfile::found`]. Save them for the next run.
    pub fn take_found(&mut self) -> Option<FoundSlots> {
        self.found.take()
    }

    fn point(&self, slot: u8) -> Option<Point> {
        let index = usize::from(slot).checked_sub(1)?;
        self.points.get(index).copied().flatten()
    }

    /// Swap counter numbers.
    pub fn progress(&self, now: Instant) -> SwapProgress {
        SwapProgress {
            clicks: self.clicks,
            confirmed: self.confirmed,
            sent: self.sent,
            acknowledged: self.acknowledged,
            missed: self.missed(),
            paced: self.paced(),
            ending: self.ending,
            target: self.target(),
            elapsed: self.elapsed(now),
        }
    }

    /// Bytes sent on 30K after each click, in the order of the clicks. The result text
    /// gives the smallest, middle and largest of them. Clicks in a row on the same
    /// loadout count as one, so the ending has one number. Empty before the first click
    /// and without a 30K connection. Stays as it is after the run until the next start.
    pub fn bytes_per_click(&self) -> Vec<u64> {
        if !self.connected || self.first_click.is_none() {
            return Vec::new();
        }
        let mut all = self.per_click.clone();
        if self.core.running() {
            all.push(self.sends.measured());
        }
        all
    }

    pub(crate) fn running(&self) -> bool {
        self.core.running()
    }

    fn target(&self) -> Option<u32> {
        match self.profile.end_on {
            EndOn::Swaps { count } | EndOn::Sent { count, .. } => Some(count),
            EndOn::Time { .. } => None,
        }
    }

    fn done(&self) -> u32 {
        match self.profile.end_on {
            EndOn::Swaps { .. } => self.confirmed,
            EndOn::Sent { .. } if self.applied() => self.acknowledged,
            EndOn::Sent { .. } => self.sent,
            EndOn::Time { .. } if self.paced() => self.sent,
            EndOn::Time { .. } => self.clicks,
        }
    }

    /// A swap can show long after its click, so this goes by the numbers in the end.
    fn missed(&self) -> u32 {
        self.missed.min(self.clicks.saturating_sub(self.confirmed))
    }

    /// Whether 30K sets the pace.
    fn paced(&self) -> bool {
        self.connected && self.profile.pace != Pace::Fixed
    }

    /// Whether the ending loadout is clicked until it shows, and only a few times. Also
    /// without a 30K connection.
    fn checks_ending(&self) -> bool {
        self.profile.pace != Pace::Fixed
    }

    fn applied(&self) -> bool {
        self.connected && self.profile.pace == Pace::Applied
    }

    fn elapsed(&self, now: Instant) -> Duration {
        match (&self.step, self.clicking_since) {
            (Step::Clicking { .. }, Some(since)) => now.saturating_duration_since(since),
            _ => self.elapsed,
        }
    }

    fn summary(&self, now: Instant) -> String {
        let seconds = self.elapsed(now).as_secs_f32();
        match self.target() {
            // The ending loadout is sent as well.
            Some(target) => {
                let done = self.done().min(target);
                format!("Swaps {done} / {target}, {seconds:.1} s")
            }
            None => format!("Swaps {}, {seconds:.1} s", self.done()),
        }
    }

    /// What is said at the end, after whether it worked.
    fn report(&self, now: Instant) -> String {
        let mut text = self.summary(now);
        if self.connected {
            let Self {
                clicks,
                sent,
                acknowledged,
                ..
            } = self;
            text += &format!(". {clicks} clicks, {sent} sent, {acknowledged} confirmed");
            if self.paced() {
                text += &format!(", {} missed", self.missed());
            }
        }
        text += match self.ending {
            Some(EndingResult::Confirmed) => ". Ending loadout confirmed.",
            Some(EndingResult::Seen) => ". Ending loadout seen at the watch point.",
            Some(EndingResult::NotSent) => {
                ". The ending loadout was clicked, but its send was not recognised."
            }
            Some(EndingResult::NotConfirmed) => {
                ". The ending loadout was sent, but the server did not confirm it."
            }
            Some(EndingResult::Unknown) if self.checks_ending() && self.watching() => {
                ". The ending loadout was clicked, but no swap was seen."
            }
            Some(EndingResult::Unknown) | None => ".",
        };
        let mut all = self.bytes_per_click();
        if !all.is_empty() {
            all.sort_unstable();
            let (least, middle, most) = (all[0], all[all.len() / 2], all[all.len() - 1]);
            text += &format!(" 30K per click: {least} / {middle} / {most} bytes.");
        }
        if !self.connected && self.profile.pace != Pace::Fixed {
            text += " No 30K connection was seen, so it used the fixed timing.";
        }
        text
    }

    fn show_progress(&mut self, now: Instant) {
        let text = self.summary(now);
        if self.profile.swap_counter {
            self.core.say(text);
        } else {
            self.core.set_text(text);
        }
    }

    fn finish(&mut self, reason: EndReason, text: String) {
        // More can still be sent for the last click, but the result is out.
        self.per_click = self.bytes_per_click();
        self.step = Step::Idle;
        self.opening = None;
        self.pending = Pending::Nothing;
        self.next_sample = None;
        self.core.end(reason, text);
    }

    fn watching(&self) -> bool {
        self.profile.watch_point.is_some()
            && (self.advanced_delay() || matches!(self.profile.end_on, EndOn::Swaps { .. }))
    }

    fn advanced_delay(&self) -> bool {
        self.profile.advanced_delay && !self.paced()
    }

    /// When the next click may happen, judging by the last one. `None` before the
    /// first.
    fn paced_due(&self) -> Option<Instant> {
        let clicked = self.clicked_at?;
        let slow = if self.slow { SLOW_DELAY } else { MIN_STEP };
        let earliest = after(clicked, self.click_delay().max(slow));
        let answered = match self.answer {
            Answer::Waiting => after(clicked, SEND_LIMIT),
            Answer::Sent { at, .. } if self.applied() => after(at, APPLY_LIMIT),
            _ => earliest,
        };
        Some(earliest.max(answered))
    }

    /// Gives up on the last click if the game has sent nothing for it.
    fn check_missed(&mut self, now: Instant) {
        let due = self.clicked_at.map(|at| after(at, SEND_LIMIT));
        if self.answer == Answer::Waiting && due.is_some_and(|due| now >= due) {
            self.answer = Answer::Missed;
            self.missed = self.missed.saturating_add(1);
            self.missed_in_a_row += 1;
            self.slow |= self.missed_in_a_row >= MISSES;
        }
    }

    /// Takes in what a 30K connection did.
    fn see_upload(&mut self, event: &Event, now: Instant) {
        let news = self.sends.see(event);
        let (Event::Upload { at, .. }, Some(first)) = (event, self.first_click) else {
            return;
        };
        if !self.core.running() {
            return;
        }
        let before = (self.sent, self.acknowledged);
        // One click sends at most one loadout.
        if let Some(number) = news
            .sent
            .filter(|_| *at >= first && self.sent < self.clicks)
        {
            self.sent += 1;
            self.unacknowledged.push(number);
            let old = |pressed: &Instant| *at > after(*pressed, SEND_LIMIT);
            while self.owed.front().is_some_and(old) {
                self.owed.pop_front();
            }
            let owed = self.owed.pop_front();
            let late = self.answer == Answer::Missed;
            let own = self.pressed_at.is_some_and(|pressed| *at >= pressed)
                && owed.is_none_or(|pressed| Some(pressed) == self.pressed_at);
            if own && (late || matches!(self.answer, Answer::Waiting | Answer::Counted)) {
                self.answer = Answer::Sent { number, at: *at };
                self.missed_in_a_row = 0;
                self.missed = self.missed.saturating_sub(late.into());
            }
        }
        for number in news.acknowledged {
            if let Some(index) = self.unacknowledged.iter().position(|n| *n == number) {
                self.unacknowledged.remove(index);
                self.acknowledged += 1;
            }
            if matches!(self.answer, Answer::Sent { number: own, .. } if own == number) {
                self.answer = Answer::Acknowledged;
            }
        }
        let clicking = matches!(self.step, Step::Clicking { .. } | Step::Ending { .. });
        if clicking && before != (self.sent, self.acknowledged) {
            self.show_progress(now);
        }
    }

    /// When the next click may happen. It waits a little longer for the first
    /// colour reading and, with advanced delay, for the last swap to register.
    fn click_due(&self, next: Instant) -> Instant {
        let needs_color = self.watching() && self.last_color.is_none();
        let next = match self.paced_due() {
            Some(due) if self.paced() => due,
            _ => next,
        };
        let needs_change = self.advanced_delay()
            && self.watching()
            && self.clicks > 0
            && !self.changed_since_click;
        if needs_color || needs_change {
            after(next, self.profile.advanced_delay_cap)
        } else {
            next
        }
    }

    /// The slot to click next, going by what is known now, and the position in the
    /// order after it.
    fn next_slot(&self) -> (Option<u8>, usize) {
        let reserved = self.profile.reserved_ending();
        if self.on_ending {
            return (reserved, self.position);
        }
        // The last regular swap must differ from the ending loadout, or
        // equipping the ending one would not be a new swap.
        let last_regular = self
            .target()
            .is_some_and(|target| self.confirmed.saturating_add(2) >= target);
        let mut position = self.position;
        for _ in 0..self.order.len() {
            let slot = self.order.get(position % self.order.len()).copied();
            position = (position + 1) % self.order.len();
            if !(last_regular && slot == reserved) {
                return (slot, position);
            }
        }
        (None, position)
    }

    fn is_on(&self, point: Point) -> bool {
        self.pointer.is_some_and(|pointer| pointer.point == point)
    }

    /// Moves the pointer to a point. If it is there already, only in case the user has
    /// bumped the mouse.
    fn move_to(&mut self, point: Point, now: Instant) {
        self.core.push(Action::MoveMouse(point));
        if !self.is_on(point) {
            let rest = if self.button_up.is_none() {
                FIRST_REST
            } else {
                REST
            };
            self.pointer = Some(Pointer {
                point,
                ready: after(now, rest),
            });
        }
    }

    /// When the pointer may leave the last slot, or go to the first.
    fn may_leave(&self, due: Instant) -> Instant {
        match self.button_up {
            Some(up) => after(up, STAY),
            None => self.clicking_since.unwrap_or(due),
        }
    }

    /// When there is something to do for a click that is due at `due`: the move, which
    /// comes as early as possible, or else the press.
    fn press_due(&self, point: Point, due: Instant) -> Instant {
        match self.pointer {
            Some(pointer) if pointer.point == point => due.max(pointer.ready),
            _ => self.may_leave(due),
        }
    }

    /// Clicks a point that the pointer has rested on.
    fn click(&mut self, point: Point, now: Instant) {
        self.move_to(point, now);
        self.clicks = self.clicks.saturating_add(1);
        self.changed_since_click = false;
        // Another click on the same loadout sends nothing, so it is measured with it.
        if self.first_click.is_none() || self.clicked_slot != self.aimed_at {
            if self.first_click.is_some() {
                self.per_click.push(self.sends.measured());
            }
            self.sends.measure(now);
        }
        self.missed_before = self.answer == Answer::Missed;
        self.after_click = self.core.next_sample();
        // For a repeated click, a send since the first one counts, also if that one was
        // counted at the watch point: its own send can still come.
        let open = matches!(self.answer, Answer::Waiting | Answer::Counted);
        if !open || self.clicked_slot != self.aimed_at {
            self.pressed_at = Some(now);
        }
        self.clicked_slot = self.aimed_at;
        self.answer = Answer::Waiting;
        self.first_click.get_or_insert(now);
        self.clicked_at = Some(now);
        if self.profile.click_hold.is_zero() {
            self.core.push(Action::Click(MouseButton::Left));
            self.clicked(point, now);
        } else {
            self.core.press(LEFT_BUTTON);
            self.pending = Pending::Down {
                point,
                until: after(now, self.profile.click_hold),
            };
        }
    }

    /// Clicks the slot that [`Self::next_slot`] has chosen.
    fn click_slot(&mut self, point: Point, now: Instant) {
        self.position = self.next_slot().1;
        self.clicked_regular = true;
        self.unseen.push_back(now);
        if self.on_ending {
            self.ending_clicks = self.ending_clicks.saturating_add(1);
        }
        self.click(point, now);
    }

    fn clicked(&mut self, point: Point, now: Instant) {
        self.clicked_at = Some(now);
        self.button_up = Some(now);
        let confirm = self.profile.equip_confirm
            && !self.paced()
            && matches!(self.step, Step::Clicking { .. });
        self.pending = if confirm {
            Pending::Equip {
                point,
                before: None,
                sample: None,
                sample_at: now,
                click_at: after(now, self.click_delay().max(RECLICK)),
                until: after(now, EQUIP_LIMIT),
            }
        } else {
            Pending::Nothing
        };
    }

    /// Does what the current click waits for. Returns true if something
    /// changed.
    fn pending_step(&mut self, now: Instant) -> bool {
        let read_again = after(now, MIN_STEP);
        if let Pending::Hover { point, until, .. } = self.pending {
            if now >= self.hover_due(point, until) {
                if self.is_on(point) {
                    self.click_slot(point, now);
                } else {
                    self.move_to(point, now);
                }
                return true;
            }
        }
        match &mut self.pending {
            Pending::Nothing => false,
            Pending::Down { point, until } => {
                let (point, due) = (*point, now >= *until);
                if due {
                    self.core.release(LEFT_BUTTON);
                    self.clicked(point, now);
                }
                due
            }
            Pending::Hover {
                point,
                sample,
                sample_at,
                ..
            } => {
                let point = *point;
                if sample.is_none() && now >= *sample_at {
                    *sample = Some(self.core.request_sample(SampleArea::SlotBorder(point)));
                    *sample_at = read_again;
                    true
                } else {
                    false
                }
            }
            Pending::Equip {
                point,
                sample,
                sample_at,
                click_at,
                until,
                ..
            } => {
                if now >= *until {
                    self.pending = Pending::Nothing;
                    true
                } else if now >= *click_at {
                    self.core.push(Action::Click(MouseButton::Left));
                    self.button_up = Some(now);
                    *click_at = after(now, self.profile.click_delay.max(RECLICK));
                    true
                } else if sample.is_none() && now >= *sample_at {
                    *sample = Some(self.core.request_sample(SampleArea::SlotCenter(*point)));
                    *sample_at = read_again;
                    true
                } else {
                    false
                }
            }
        }
    }

    /// When hover confirm is over: the move if there was none, or else the press.
    fn hover_due(&self, point: Point, until: Instant) -> Instant {
        match self.pointer {
            Some(pointer) if pointer.point == point => until.max(pointer.ready),
            _ => until,
        }
    }

    /// When `pending_step` has something to do.
    fn pending_deadline(&self) -> Option<Instant> {
        let read = |sample: Option<u64>, at: Instant| sample.is_none().then_some(at);
        match self.pending {
            Pending::Nothing => None,
            Pending::Down { until, .. } => Some(until),
            Pending::Hover {
                point,
                sample,
                sample_at,
                until,
                ..
            } => {
                let due = self.hover_due(point, until);
                read(sample, sample_at).into_iter().chain([due]).min()
            }
            Pending::Equip {
                sample,
                sample_at,
                click_at,
                until,
                ..
            } => read(sample, sample_at)
                .into_iter()
                .chain([click_at, until])
                .min(),
        }
    }

    fn see_border(&mut self, id: u64, white: u32, now: Instant) {
        let Pending::Hover {
            point,
            before,
            sample,
            until,
            ..
        } = &mut self.pending
        else {
            return;
        };
        if *sample != Some(id) {
            return;
        }
        *sample = None;
        let point = *point;
        match *before {
            None => {
                *before = Some(white);
                self.move_to(point, now);
            }
            // The press comes once the pointer has rested there.
            Some(before) if white >= before.saturating_add(HOVER_POINTS) => {
                *until = now.min(*until);
            }
            Some(_) => {}
        }
    }

    /// Takes a colour if it is the one equip confirm asked for.
    fn see_flash(&mut self, id: u64, color: Rgb) -> bool {
        let Pending::Equip { before, sample, .. } = &mut self.pending else {
            return false;
        };
        if *sample != Some(id) {
            return false;
        }
        *sample = None;
        let level = color.brightness();
        match *before {
            None => *before = Some(level),
            Some(before) if level >= before.saturating_add(FLASH) => {
                self.pending = Pending::Nothing;
            }
            Some(_) => {}
        }
        true
    }

    fn click_delay(&self) -> Duration {
        self.profile.click_delay.max(MIN_STEP)
    }

    fn begin_clicking(&mut self, now: Instant) {
        self.connected = self.sends.live(now);
        let limit = match self.profile.end_on {
            EndOn::Swaps { count } => self.profile.safety_per_swap.saturating_mul(count),
            EndOn::Time { duration } => duration,
            EndOn::Sent { at_most, .. } => at_most,
        };
        self.on_ending =
            self.profile.reserved_ending().is_some() && self.target().is_some_and(|n| n <= 1);
        self.pointer = None;
        self.button_up = None;
        self.clicking_since = Some(now);
        self.clicking_until = Some(after(now, limit));
        self.next_sample = self.watching().then_some(now);
        self.step = Step::Clicking { next: now };
        self.show_progress(now);
    }

    fn end_clicking(&mut self, now: Instant, next: Instant) {
        self.elapsed = self.elapsed(now);
        self.pending = Pending::Nothing;
        let wanted = self.profile.ending_clicks > 0 || self.on_ending;
        if self.checks_ending() && self.profile.ending_loadout.is_some() && wanted {
            let next = if self.paced() {
                now
            } else if self.on_ending && !self.timed_out {
                // It is the next swap of the sequence.
                self.click_due(next)
            } else {
                after(now, Duration::from_millis(ENDING_WAITS[0]))
            };
            // It goes on looking at the watch point.
            self.step = Step::Ending { clicks: 0, next };
            return;
        }
        self.next_sample = None;
        let equipped = self.on_ending && !self.timed_out;
        let left = match self.profile.ending_loadout {
            Some(_) if !equipped => self.profile.ending_clicks,
            _ => 0,
        };
        let next = if left > 0 {
            after(now, self.ending_wait(left))
        } else {
            next
        };
        self.ending = (left > 0 || equipped).then_some(EndingResult::Unknown);
        self.step = Step::EndingClicks { left, next };
    }

    /// Whether the last click was on the ending loadout. A second click on a
    /// loadout that is on its way would send nothing.
    fn clicked_ending(&self) -> bool {
        self.clicked_slot.is_some() && self.clicked_slot == self.profile.ending_loadout
    }

    fn ending_point(&self) -> Option<Point> {
        self.profile
            .ending_loadout
            .and_then(|slot| self.point(slot))
    }

    /// When `ending_step` has something to do, besides looking at the watch point.
    fn ending_due(&self, clicks: u32, next: Instant) -> Instant {
        let due = match self.answer {
            Answer::Sent { at, .. } if self.paced() && self.clicked_ending() => {
                return after(at, APPLY_LIMIT);
            }
            _ if self.ending_seen || clicks >= ENDING_CLICKS => return next,
            _ if clicks == 0 && self.paced() => self.paced_due().unwrap_or(next),
            _ => next,
        };
        self.ending_point()
            .map_or(due, |point| self.press_due(point, due))
    }

    /// One pass of the ending, unless the pace is [`Pace::Fixed`]. What 30K says only
    /// counts if there was a connection from the start. Returns true if something
    /// changed.
    fn ending_step(&mut self, clicks: u32, next: Instant, now: Instant) -> bool {
        self.look(now);
        if self.pending != Pending::Nothing {
            return self.pending_step(now);
        }
        if clicks == 0 && self.paced() {
            self.check_missed(now);
        }
        let own = self.paced() && self.clicked_ending();
        if self.answer == Answer::Acknowledged && own {
            // Not again if it was seen, or if the last regular click had it on already.
            if !self.ending_seen {
                self.count_ending();
            }
            self.end_ending(EndingResult::Confirmed, now);
            return true;
        }
        if now < self.ending_due(clicks, next) {
            return false;
        }
        if own && matches!(self.answer, Answer::Sent { .. }) {
            self.end_ending(EndingResult::NotConfirmed, now);
        } else if self.ending_seen {
            self.end_ending(EndingResult::Seen, now);
        } else if clicks >= ENDING_CLICKS {
            let result = if self.paced() {
                EndingResult::NotSent
            } else {
                EndingResult::Unknown
            };
            self.end_ending(result, now);
        } else if let Some(point) = self.ending_point().filter(|point| !self.is_on(*point)) {
            self.move_to(point, now);
        } else {
            self.step = Step::Ending {
                clicks: clicks + 1,
                // From when the button comes up.
                next: after(now, self.profile.click_hold.saturating_add(SEND_LIMIT)),
            };
            self.aimed_at = self.profile.ending_loadout;
            if let Some(point) = self.ending_point() {
                self.click(point, now);
                self.ending_from.get_or_insert(self.after_click);
            }
        }
        true
    }

    /// Counts a swap that showed during the ending, if that is the last of those to do.
    fn count_ending(&mut self) {
        let wanted = self.target().is_some_and(|n| self.confirmed < n);
        if self.on_ending && !self.timed_out && wanted && self.confirmed < self.clicks {
            self.confirmed += 1;
        }
    }

    /// Gives up on clicks whose swap should have shown by now, but keeps this many.
    fn forget_unseen(&mut self, keep: usize, now: Instant) {
        let limit = self
            .shows_after
            .map_or(LATE, |longest| longest.saturating_add(LATER).min(LATE));
        let late = |at: &Instant| now > after(*at, limit);
        while self.unseen.len() > keep && self.unseen.front().is_some_and(late) {
            self.unseen.pop_front();
        }
    }

    /// The colour at the watch point changed during the ending, and the time before at
    /// `before`.
    fn see_ending(&mut self, id: u64, before: Option<Instant>, now: Instant) {
        if before.is_some_and(|before| now < after(before, REST)) {
            // An icon that fades changes several times.
            return;
        }
        self.forget_unseen(0, now);
        if self.unseen.pop_front().is_some() {
            // The game swaps in the order of the clicks. If that click did nothing, this is
            // the ending already, which nothing can tell. Then it is only clicked again.
            let missed = std::mem::take(&mut self.missed_before);
            self.missed = self.missed.saturating_sub(missed.into());
        } else if !self.ending_seen && self.ending_from.is_some_and(|from| id >= from) {
            self.ending_seen = true;
        } else {
            return;
        }
        self.count_ending();
        self.show_progress(now);
    }

    fn end_ending(&mut self, result: EndingResult, now: Instant) {
        self.ending = Some(result);
        self.next_sample = None;
        self.step = Step::EndingClicks {
            left: 0,
            next: after(now, self.ending_wait(0)),
        };
    }

    /// The wait before an ending click, with this many left including it, or
    /// before closing the inventory.
    fn ending_wait(&self, left: u32) -> Duration {
        if left == 0 {
            return Duration::ZERO;
        }
        let done = self.profile.ending_clicks.saturating_sub(left);
        let index = usize::try_from(done).unwrap_or(usize::MAX);
        let [.., last] = ENDING_WAITS;
        Duration::from_millis(ENDING_WAITS.get(index).copied().unwrap_or(last))
    }

    /// The page is open, or it is not and will not be.
    fn opened(&mut self, result: Opened, now: Instant) {
        let game = self.opening.take().and_then(|opening| opening.game());
        let (problem, close) = match result {
            Opened::Yes { points, grid } => {
                self.points = points;
                let count = grid.as_ref().map(|grid| grid.slots.len());
                if let (Some(grid), Some(game)) = (grid, game) {
                    let found = FoundSlots::new(&grid.slots, game);
                    self.found = Some(found).filter(|f| self.profile.found.as_ref() != Some(f));
                }
                let slots = self.order.iter().chain(&self.profile.ending_loadout);
                let missing = slots.copied().find(|slot| self.point(*slot).is_none());
                let Some(slot) = missing else {
                    self.begin_clicking(now);
                    return;
                };
                let problem = match count {
                    Some(count) => {
                        format!("Loadout {slot} is not there: the page shows {count} slots.")
                    }
                    None => format!(
                        "The slots on the loadout page cannot be told apart, and loadout {slot} \
                         was not captured by hand."
                    ),
                };
                (problem, true)
            }
            Opened::No { problem, close } => (problem, close),
        };
        // Nothing was clicked, so there is nothing to wait for.
        self.release_ports(Direction::Up);
        self.release_ports(Direction::Down);
        self.problem = Some(problem);
        let until = if close {
            self.press_for(self.profile.menu.inventory_key, now)
        } else {
            now
        };
        self.step = Step::GiveUp { until };
    }

    /// When the clicking step has something to do for the next slot. Hover confirm
    /// first looks at the slot without the pointer, so it does not move early.
    fn slot_due(&self, next: Instant) -> Instant {
        let due = self.click_due(next);
        let point = self.next_slot().0.and_then(|slot| self.point(slot));
        match point {
            Some(_) if self.profile.hover_confirm => due.max(self.may_leave(due)),
            Some(point) => self.press_due(point, due),
            None => due,
        }
    }

    /// When `Step::EndingClicks` has something to do.
    fn ending_click_due(&self, left: u32, next: Instant) -> Instant {
        let point = self.ending_point().filter(|_| left > 0);
        point.map_or(next, |point| self.press_due(point, next))
    }

    /// Asks for the colour at the watch point, if it is time.
    fn look(&mut self, now: Instant) {
        if self.next_sample.is_some_and(|at| now >= at) {
            if let Some(point) = self.profile.watch_point {
                self.core.request_sample(SampleArea::Pixel(point));
            }
            self.next_sample = Some(after(now, self.profile.watch_interval.max(MIN_STEP)));
        }
    }

    /// One pass of the clicking step. Returns true if something changed.
    fn click_step(&mut self, next: Instant, now: Instant) -> bool {
        self.look(now);
        if matches!(self.pending, Pending::Down { .. }) {
            return self.pending_step(now);
        }
        if self.paced() {
            self.check_missed(now);
        }

        if self.target().is_some_and(|target| self.done() >= target) {
            self.end_clicking(now, next);
            return true;
        }
        if self.clicking_until.is_some_and(|until| now >= until) {
            self.timed_out = !matches!(self.profile.end_on, EndOn::Time { .. });
            self.end_clicking(now, next);
            return true;
        }
        if !self.on_ending
            && self.profile.reserved_ending().is_some()
            && self
                .target()
                .is_some_and(|target| self.confirmed.saturating_add(1) >= target)
        {
            self.on_ending = true;
        }
        if self.on_ending && self.checks_ending() {
            self.end_clicking(now, next);
            return true;
        }
        if matches!(self.pending, Pending::Hover { .. }) && self.next_slot().0 != self.aimed_at {
            // Another swap has shown since, so it is not that slot's turn any more.
            self.pending = Pending::Nothing;
        }
        if self.pending != Pending::Nothing {
            return self.pending_step(now);
        }
        if now < self.slot_due(next) {
            return false;
        }
        let slot = self.next_slot().0;
        let point = slot.and_then(|slot| self.point(slot));
        let hover_confirm = self.profile.hover_confirm;
        if let Some(point) = point.filter(|point| !hover_confirm && !self.is_on(*point)) {
            // The slot is chosen again for the press, so this can still change.
            self.move_to(point, now);
            return true;
        }
        self.aimed_at = slot;
        self.step = Step::Clicking {
            next: after(now, self.click_delay()),
        };
        if let Some(point) = point {
            if self.profile.hover_confirm {
                self.pending = Pending::Hover {
                    point,
                    before: None,
                    sample: None,
                    sample_at: now,
                    until: after(now, HOVER_LIMIT),
                };
            } else {
                self.click_slot(point, now);
            }
        }
        self.show_progress(now);
        true
    }

    fn hold_ports(&mut self) {
        let held: Vec<_> = self.profile.ports.held().collect();
        if self.profile.ports.auto_disable_buffering {
            for &(port, _) in &held {
                self.core.set_module(Module::Buffering(port), false);
            }
        }
        for (port, direction) in held {
            self.core.set_module(Module::Block(port, direction), true);
        }
    }

    fn release_ports(&mut self, which: Direction) {
        for port in [Port::P3074, Port::P27K] {
            self.core.restore(Module::Block(port, which));
        }
    }

    fn holds(&self, which: Direction) -> bool {
        [Port::P3074, Port::P27K]
            .into_iter()
            .any(|port| self.core.owns(Module::Block(port, which)))
    }

    fn press_for(&mut self, key: Input, now: Instant) -> Instant {
        self.core.press(key);
        after(now, self.profile.menu.hold())
    }

    fn sequence_done(&mut self, now: Instant) {
        self.step = Step::HoldUploads {
            until: if self.holds(Direction::Up) || self.holds(Direction::Down) {
                after(now, self.profile.ports.untick_delay)
            } else {
                now
            },
        };
    }

    fn complete(&mut self, now: Instant) {
        let report = self.report(now);
        let shown = self.confirmed > 0 || self.sent > 0;
        let (reason, start) = match self.ending {
            _ if self.timed_out => (EndReason::TimedOut, "Swap ran out of time."),
            Some(EndingResult::NotConfirmed) => (
                EndReason::TimedOut,
                "Swap done, but the ending loadout is not confirmed.",
            ),
            _ if !shown && self.watching() && self.clicked_regular => {
                (EndReason::TimedOut, "Swap ended, but no swap was seen.")
            }
            // 30K alone does not tell: not every send is recognised.
            _ if !shown && (self.paced() || self.watching()) => (
                EndReason::Completed,
                "Swap ended. Limiter could not tell whether the loadouts changed.",
            ),
            _ => (EndReason::Completed, "Swap done."),
        };
        self.finish(reason, format!("{start} {report}"));
    }

    /// Runs one due step. Returns true if there may be more to do at `now`.
    fn advance(&mut self, now: Instant) -> bool {
        let menu = self.profile.menu;
        match self.step {
            Step::Idle => false,
            Step::Clicking { next } => self.click_step(next, now),
            Step::Opening => {
                let Some(opening) = &mut self.opening else {
                    return false;
                };
                match opening.advance(&mut self.core, now) {
                    Ok(more) => more,
                    Err(result) => {
                        self.opened(result, now);
                        true
                    }
                }
            }
            Step::GiveUp { until } if now >= until => {
                self.core.release(menu.inventory_key);
                let problem = self.problem.take().unwrap_or_default();
                let text = format!("Swap stopped before the first click. {problem}");
                self.finish(EndReason::TimedOut, text);
                true
            }
            Step::Ending { clicks, next } => self.ending_step(clicks, next, now),
            Step::EndingClicks { .. } if self.pending != Pending::Nothing => self.pending_step(now),
            Step::EndingClicks { left, next } if now >= self.ending_click_due(left, next) => {
                let point = self.ending_point().filter(|_| left > 0);
                if let Some(point) = point.filter(|point| !self.is_on(*point)) {
                    self.move_to(point, now);
                } else if left > 0 {
                    let wait = self.ending_wait(left - 1);
                    self.step = Step::EndingClicks {
                        left: left - 1,
                        next: after(now, wait),
                    };
                    self.aimed_at = self.profile.ending_loadout;
                    if let Some(point) = point {
                        self.click(point, now);
                    }
                } else if self.profile.close_inventory {
                    let until = self.press_for(menu.inventory_key, now);
                    self.step = Step::CloseDown { until };
                } else {
                    self.sequence_done(now);
                }
                true
            }
            Step::CloseDown { until } if now >= until => {
                self.core.release(menu.inventory_key);
                self.sequence_done(now);
                true
            }
            Step::HoldUploads { until } if now >= until => {
                self.release_ports(Direction::Up);
                self.step = Step::HoldDownloads {
                    until: if self.holds(Direction::Down) {
                        after(now, self.profile.ports.down_extra_delay)
                    } else {
                        now
                    },
                };
                true
            }
            Step::HoldDownloads { until } if now >= until => {
                self.release_ports(Direction::Down);
                self.complete(now);
                true
            }
            _ => false,
        }
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        while self.advance(now) {}
        self.core.take()
    }

    /// The watch point showed a swap, so its click was not missed, whatever 30K says.
    fn counted(&mut self, sample: u64) {
        // One that was asked for before the last click shows the one before it.
        let last = sample >= self.after_click;
        let missed = if last {
            self.answer == Answer::Missed
        } else {
            std::mem::take(&mut self.missed_before)
        };
        self.missed = self.missed.saturating_sub(missed.into());
        self.missed_in_a_row = 0;
        if last && matches!(self.answer, Answer::Waiting | Answer::Missed) {
            self.answer = Answer::Counted;
            self.owed.extend(self.pressed_at);
        }
    }

    fn see_color(&mut self, id: u64, color: Rgb, now: Instant) {
        let Some(last) = self.last_color else {
            self.last_color = Some(color);
            return;
        };
        if color.difference(last) <= self.profile.watch_tolerance {
            return;
        }
        self.last_color = Some(color);
        let before = self.changed_at.replace(now);
        if matches!(self.step, Step::Ending { .. }) {
            self.see_ending(id, before, now);
            return;
        }
        self.changed_since_click = true;
        // A swap needs a click, so a fading icon cannot count more than once.
        let expected = !self.on_ending || self.ending_clicks > 0;
        if expected && self.confirmed < self.clicks {
            self.confirmed += 1;
            self.forget_unseen(1, now);
            let certain = self.unseen.len() == 1;
            if let Some(clicked) = self.unseen.pop_front().filter(|_| certain) {
                let time = now.saturating_duration_since(clicked);
                self.shows_after = self.shows_after.max(Some(time));
            }
            self.counted(id);
            self.show_progress(now);
        }
    }
}

impl Macro for SwapMacro {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
        // Also if it does not run: the numbers of the last run are not its own.
        self.first_click = None;
        if let Err(problem) = self.profile.validate() {
            self.finish(EndReason::NotConfigured, problem);
            return self.core.take();
        }
        if self.core.focused() == Some(false) {
            // Clicks would land in another window.
            self.finish(
                EndReason::FocusLost,
                "Swap not run: Destiny is not in front.".into(),
            );
            return self.core.take();
        }
        self.order = self.profile.click_order();
        self.points.clear();
        self.found = None;
        self.problem = None;
        self.position = 0;
        self.clicks = 0;
        self.clicked_regular = false;
        self.confirmed = 0;
        self.sent = 0;
        self.pending = Pending::Nothing;
        self.on_ending = false;
        self.ending_clicks = 0;
        self.changed_since_click = false;
        self.last_color = None;
        self.changed_at = None;
        self.unseen.clear();
        self.shows_after = None;
        self.ending_from = None;
        self.ending_seen = false;
        self.next_sample = None;
        self.clicking_since = None;
        self.clicking_until = None;
        self.elapsed = Duration::ZERO;
        self.timed_out = false;
        self.connected = false;
        self.answer = Answer::NoClick;
        self.aimed_at = None;
        self.clicked_slot = None;
        self.first_click = None;
        self.pressed_at = None;
        self.clicked_at = None;
        self.unacknowledged.clear();
        self.acknowledged = 0;
        self.missed = 0;
        self.missed_in_a_row = 0;
        self.missed_before = false;
        self.after_click = 0;
        self.owed.clear();
        self.per_click.clear();
        self.slow = false;
        self.ending = None;

        self.core.begin("Opening loadouts");
        self.hold_ports();
        let numbered = (1..).zip(&self.profile.slots);
        let by_hand = numbered.filter_map(|(number, slot)| Some((number, slot.point?)));
        let mut opening = Opening::begin(
            &mut self.core,
            self.profile.menu,
            self.profile.found.clone(),
            by_hand.collect(),
            now,
        );
        let slots = self.order.iter().chain(&self.profile.ending_loadout);
        opening.highest = slots.copied().max().unwrap_or(0).into();
        self.opening = Some(opening);
        self.step = Step::Opening;
        self.run(now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Swap cancelled.".into());
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "Swap stopped: Destiny lost focus.".into(),
            );
            return self.core.take();
        }
        if let Event::Upload { .. } = event {
            self.see_upload(event, now);
            return self.run(now);
        }
        if let Some(opening) = &mut self.opening {
            if let Err(result) = opening.see(&mut self.core, event, now) {
                self.opened(result, now);
            }
            return self.run(now);
        }
        if !matches!(self.step, Step::Clicking { .. } | Step::Ending { .. }) {
            return self.core.take();
        }
        match *event {
            Event::PixelSample { id, color } if self.core.accept_sample(id) => {
                if !self.see_flash(id, color) {
                    self.see_color(id, color, now);
                }
            }
            Event::BorderSample { id, white } if self.core.accept_sample(id) => {
                self.see_border(id, white, now);
            }
            _ => return self.core.take(),
        }
        self.run(now)
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        match self.step {
            Step::Idle => None,
            // Nothing else is done before the release, not even at the time limit.
            Step::Clicking { .. } | Step::Ending { .. }
                if matches!(self.pending, Pending::Down { .. }) =>
            {
                self.pending_deadline()
            }
            Step::Clicking { next } => [
                Some(
                    self.pending_deadline()
                        .unwrap_or_else(|| self.slot_due(next)),
                ),
                self.next_sample,
                self.clicking_until,
            ]
            .into_iter()
            .flatten()
            .min(),
            Step::EndingClicks { left, next } => Some(
                self.pending_deadline()
                    .unwrap_or_else(|| self.ending_click_due(left, next)),
            ),
            Step::Ending { clicks, next } => {
                [Some(self.ending_due(clicks, next)), self.next_sample]
                    .into_iter()
                    .flatten()
                    .min()
            }
            Step::Opening => self.opening.as_ref()?.next_deadline(),
            Step::GiveUp { until }
            | Step::CloseDown { until }
            | Step::HoldUploads { until }
            | Step::HoldDownloads { until } => Some(until),
        }
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
