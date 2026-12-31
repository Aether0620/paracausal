//! Loadout swap macro.
//!
//! Holds the chosen ports, opens the loadouts menu, clicks through loadouts
//! until the end condition, finishes on the ending loadout, closes the
//! inventory and then releases the ports.
//!
//! What the game sends on 30K sets the pace, see [`Pace`]. Without a 30K
//! connection it clicks at a fixed rate.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::sends::Sends;
use crate::types::{
    after, Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Point, Port,
    Rgb, SampleArea, Status, MAX_WAIT,
};

/// Loadout slots per profile, numbered 1 to 20.
pub const SLOT_COUNT: usize = 20;

/// Smallest delay between clicks or samples, so a zero setting cannot spin.
const MIN_STEP: Duration = Duration::from_millis(1);

const LEFT_BUTTON: Input = Input::Mouse(MouseButton::Left);

/// Hover confirm: white border points that have to appear, and the time limit.
const HOVER_POINTS: u32 = 4;
const HOVER_LIMIT: Duration = Duration::from_millis(60);
/// Equip confirm: brightness gain that counts as the flash, shortest time
/// between clicks, and the time limit.
const FLASH: u8 = 35;
const RECLICK: Duration = Duration::from_millis(15);
const EQUIP_LIMIT: Duration = Duration::from_millis(300);
/// QuickSwap: time between looks for the open inventory, how long to look, and
/// how many of the 10 points have to match.
const INVENTORY_CHECK: Duration = Duration::from_millis(6);
const INVENTORY_LIMIT: Duration = Duration::from_millis(2000);
const INVENTORY_POINTS: u32 = 5;
/// The open page: time between looks at its mark, and how long to look.
const MARK_CHECK: Duration = Duration::from_millis(5);
const MARK_LIMIT: Duration = Duration::from_millis(500);
/// The darkest channel of the mark. It was at least 200 when it was found, and
/// a part of it at most 143 without the page.
const MARK_BRIGHT: u8 = 170;
/// Pace: a click without a send after this long was missed. After so many in a
/// row, clicks stay at least this far apart.
const SEND_LIMIT: Duration = Duration::from_millis(180);
const MISSES: u32 = 3;
const SLOW_DELAY: Duration = Duration::from_millis(130);
/// Longest wait for the server to acknowledge a loadout.
const APPLY_LIMIT: Duration = Duration::from_millis(500);
/// Ending loadout: time between clicks, and how long to click without a send.
const ENDING_DELAY: Duration = Duration::from_millis(60);
const ENDING_LIMIT: Duration = Duration::from_millis(400);
/// Fixed timing: waits before each of the ending clicks, in ms. Further ones use the last.
const ENDING_WAITS: [u64; 8] = [200, 50, 50, 10, 10, 10, 10, 10];

/// One loadout slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadoutSlot {
    /// Included when the order is [`SwapOrder::Slots`].
    pub enabled: bool,
    /// Where to click.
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
/// the clicking begins, or they work like `Fixed` and say so at the end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pace {
    /// Until the game has sent the loadout, but at least
    /// [`SwapProfile::click_delay`]. After 180 ms without that, the click was
    /// missed. After 3 misses in a row, clicks stay at least 130 ms apart.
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
    /// The game did not send it within 400 ms of clicking.
    NotSent,
    /// The game sent it, but the server did not acknowledge it within 500 ms.
    NotConfirmed,
    /// Clicked with the fixed timing, which does not check it.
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
    /// How many times the loadout key is pressed.
    pub loadout_presses: u8,
    /// How long each key is held. BobLimt presses and releases at once.
    pub key_hold: Duration,
    /// Wait after each loadout keypress.
    pub loadout_key_gap: Duration,
    /// After the inventory key, look for the open inventory on the screen for up
    /// to this long before `inventory_settle` starts. `None` = do not look.
    /// Only QuickSwap does it.
    pub inventory_watch: Option<Duration>,
    /// Wait after the inventory key, or after it was seen to open.
    pub inventory_settle: Duration,
    /// Wait after the loadout keypresses, before the first click.
    pub loadout_settle: Duration,
    /// A pixel that is bright once the loadout page is open, from
    /// [`FoundSlots::open_mark_in`](crate::FoundSlots::open_mark_in). Clicking
    /// then starts as soon as it is, or after 500 ms, instead of after
    /// `loadout_settle`.
    pub open_mark: Option<Point>,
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
            open_mark: None,
        }
    }
}

/// Settings for one swap sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapProfile {
    /// Slots 1-20, at index 0-19.
    pub slots: [LoadoutSlot; SLOT_COUNT],
    /// Click order.
    pub order: SwapOrder,
    /// When to stop.
    pub end_on: EndOn,
    /// What the next click waits for.
    pub pace: Pace,
    /// Time between clicks. The shortest one, unless the pace is fixed.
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
    /// their own waits, except with QuickSwap. The number is only for the fixed
    /// timing. Otherwise it clicks every 60 ms until the loadout is sent, for up
    /// to 400 ms, and then waits up to 500 ms for the server.
    pub ending_clicks: u32,
    /// With [`EndOn::Swaps`], keep the last counted swap for the ending loadout.
    /// Unless the timing is fixed, it counts once the server acknowledged it.
    pub reserve_ending: bool,
    /// Wait between the last click and closing the inventory.
    pub close_delay: Duration,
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
            close_delay: Duration::ZERO,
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

    /// QuickSwap: opens the menu, equips one loadout and closes the menu. Holds
    /// no ports. As in BobLimt it watches the screen for up to 2 s for the
    /// inventory to open. `open_delay`, 500 ms in BobLimt, is an extra wait after
    /// that, whether or not it was seen. The key settings are the ones in
    /// [`SwapProfile::menu`].
    pub fn quick_swap(slot: u8, point: Point, open_delay: Duration) -> Self {
        let mut profile = Self {
            order: SwapOrder::Custom(vec![slot]),
            // Straight to the ending clicks.
            end_on: EndOn::Time {
                duration: Duration::ZERO,
            },
            pace: Pace::Fixed,
            click_delay: Duration::from_millis(30),
            advanced_delay: false,
            swap_counter: false,
            ending_loadout: Some(slot),
            ending_clicks: 5,
            close_delay: Duration::from_millis(120),
            close_inventory: true,
            menu: MenuTiming {
                inventory_watch: Some(INVENTORY_LIMIT),
                loadout_key_gap: Duration::ZERO,
                inventory_settle: open_delay,
                loadout_settle: Duration::from_millis(200),
                ..MenuTiming::default()
            },
            ..Self::default()
        }
        .without_ports();
        if let Some(target) = usize::from(slot)
            .checked_sub(1)
            .and_then(|index| profile.slots.get_mut(index))
        {
            target.point = Some(point);
        }
        profile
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
            if self.point(slot).is_none() {
                return Err(format!("Loadout {slot} has no click point."));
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

    fn point(&self, slot: u8) -> Option<Point> {
        self.slots.get(usize::from(slot).checked_sub(1)?)?.point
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
    /// Clicks that the game sent nothing for. Always 0 with the fixed timing.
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
    InventoryDown {
        until: Instant,
    },
    /// Looking for the open inventory. One request at a time.
    InventoryWatch {
        sample: Option<u64>,
        sample_at: Instant,
        until: Instant,
    },
    InventorySettle {
        until: Instant,
    },
    LoadoutDown {
        left: u8,
        until: Instant,
    },
    LoadoutGap {
        left: u8,
        until: Instant,
    },
    LoadoutSettle {
        until: Instant,
    },
    /// Looking for the mark of the open page. One request at a time.
    LoadoutWatch {
        mark: Point,
        sample: Option<u64>,
        sample_at: Instant,
        until: Instant,
    },
    Clicking {
        next: Instant,
    },
    EndingClicks {
        left: u32,
        next: Instant,
    },
    /// Clicking the ending loadout until it is confirmed. `first` is the first
    /// click for this.
    Ending {
        first: Option<Instant>,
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

/// What came of the last click, judging by 30K.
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
    Missed,
}

/// Runs one [`SwapProfile`].
#[derive(Debug)]
pub struct SwapMacro {
    core: Core,
    profile: SwapProfile,
    order: Vec<u8>,
    step: Step,
    pending: Pending,
    position: usize,
    clicks: u32,
    confirmed: u32,
    sent: u32,
    /// Clicking the reserved ending loadout.
    on_ending: bool,
    ending_clicks: u32,
    changed_since_click: bool,
    last_color: Option<Rgb>,
    next_sample: Option<Instant>,
    clicking_since: Option<Instant>,
    clicking_until: Option<Instant>,
    elapsed: Duration,
    timed_out: bool,
    /// The mark of the open page did not show.
    no_mark: bool,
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
            pending: Pending::Nothing,
            position: 0,
            clicks: 0,
            confirmed: 0,
            sent: 0,
            on_ending: false,
            ending_clicks: 0,
            changed_since_click: false,
            last_color: None,
            next_sample: None,
            clicking_since: None,
            clicking_until: None,
            elapsed: Duration::ZERO,
            timed_out: false,
            no_mark: false,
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

    /// Swap counter numbers.
    pub fn progress(&self, now: Instant) -> SwapProgress {
        SwapProgress {
            clicks: self.clicks,
            confirmed: self.confirmed,
            sent: self.sent,
            acknowledged: self.acknowledged,
            missed: self.missed,
            paced: self.paced(),
            ending: self.ending,
            target: self.target(),
            elapsed: self.elapsed(now),
        }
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

    /// Whether 30K sets the pace.
    fn paced(&self) -> bool {
        self.connected && self.profile.pace != Pace::Fixed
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
                missed,
                ..
            } = self;
            text += &format!(". {clicks} clicks, {sent} sent, {acknowledged} confirmed");
            if self.paced() {
                text += &format!(", {missed} missed");
            }
        }
        text += match self.ending {
            Some(EndingResult::Confirmed) => ". Ending loadout confirmed.",
            Some(EndingResult::NotSent) => {
                ". The game did not send the ending loadout. It may have been on already."
            }
            Some(EndingResult::NotConfirmed) => {
                ". The ending loadout was sent, but the server did not confirm it."
            }
            Some(EndingResult::Unknown) | None => ".",
        };
        if !self.connected && self.profile.pace != Pace::Fixed {
            text += " No 30K connection was seen, so it used the fixed timing.";
        }
        if self.no_mark {
            text += " The loadout page was not recognised. If clicks missed the slots, search \
                     for them again.";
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
        self.step = Step::Idle;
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
            let late = self.answer == Answer::Missed;
            let own = self.pressed_at.is_some_and(|pressed| *at >= pressed);
            if own && (late || self.answer == Answer::Waiting) {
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

    fn next_slot(&mut self) -> Option<u8> {
        let reserved = self.profile.reserved_ending();
        if self.on_ending {
            return reserved;
        }
        // The last regular swap must differ from the ending loadout, or
        // equipping the ending one would not be a new swap.
        let last_regular = self
            .target()
            .is_some_and(|target| self.confirmed.saturating_add(2) >= target);
        for _ in 0..self.order.len() {
            let slot = self.order.get(self.position % self.order.len()).copied();
            self.position = (self.position + 1) % self.order.len();
            if !(last_regular && slot == reserved) {
                return slot;
            }
        }
        None
    }

    /// Clicks a point the pointer is on.
    fn click(&mut self, point: Point, now: Instant) {
        self.clicks = self.clicks.saturating_add(1);
        self.changed_since_click = false;
        // For a repeated click, a send since the first one counts.
        if self.answer != Answer::Waiting || self.clicked_slot != self.aimed_at {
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

    fn clicked(&mut self, point: Point, now: Instant) {
        self.clicked_at = Some(now);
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
                before,
                sample,
                sample_at,
                until,
            } => {
                let point = *point;
                if now >= *until {
                    if before.is_none() {
                        self.core.push(Action::MoveMouse(point));
                    }
                    self.click(point, now);
                    true
                } else if sample.is_none() && now >= *sample_at {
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

    /// When `pending_step` has something to do.
    fn pending_deadline(&self) -> Option<Instant> {
        let read = |sample: Option<u64>, at: Instant| sample.is_none().then_some(at);
        match self.pending {
            Pending::Nothing => None,
            Pending::Down { until, .. } => Some(until),
            Pending::Hover {
                sample,
                sample_at,
                until,
                ..
            } => read(sample, sample_at).into_iter().chain([until]).min(),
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
                self.core.push(Action::MoveMouse(point));
            }
            Some(before) if white >= before.saturating_add(HOVER_POINTS) => {
                self.click(point, now);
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
        self.clicking_since = Some(now);
        self.clicking_until = Some(after(now, limit));
        self.next_sample = self.watching().then_some(now);
        self.step = Step::Clicking { next: now };
        self.show_progress(now);
    }

    fn end_clicking(&mut self, now: Instant, next: Instant) {
        self.elapsed = self.elapsed(now);
        self.next_sample = None;
        self.pending = Pending::Nothing;
        let wanted = self.profile.ending_clicks > 0 || self.on_ending;
        if self.paced() && self.profile.ending_loadout.is_some() && wanted {
            self.step = Step::Ending {
                first: None,
                next: now,
            };
            return;
        }
        let equipped = self.on_ending && !self.timed_out;
        let left = match self.profile.ending_loadout {
            Some(_) if !equipped => self.profile.ending_clicks,
            _ => 0,
        };
        let next = if left > 0 && !self.is_quick() {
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

    /// When `ending_step` has something to do.
    fn ending_due(&self, first: Option<Instant>, next: Instant) -> Instant {
        match (self.answer, first) {
            (Answer::Sent { at, .. }, _) if self.clicked_ending() => after(at, APPLY_LIMIT),
            (_, None) => self.paced_due().unwrap_or(next),
            (_, Some(first)) => next.min(after(first, ENDING_LIMIT)),
        }
    }

    /// One pass of the ending with the pace of 30K. Returns true if something
    /// changed.
    fn ending_step(&mut self, first: Option<Instant>, next: Instant, now: Instant) -> bool {
        if self.pending != Pending::Nothing {
            return self.pending_step(now);
        }
        if first.is_none() {
            self.check_missed(now);
        }
        if self.answer == Answer::Acknowledged && self.clicked_ending() {
            if self.on_ending && !self.timed_out {
                self.confirmed = self.confirmed.saturating_add(1);
            }
            self.end_ending(EndingResult::Confirmed, now);
            return true;
        }
        if now < self.ending_due(first, next) {
            return false;
        }
        if self.clicked_ending() && matches!(self.answer, Answer::Sent { .. }) {
            self.end_ending(EndingResult::NotConfirmed, now);
        } else if first.is_some_and(|first| now >= after(first, ENDING_LIMIT)) {
            self.end_ending(EndingResult::NotSent, now);
        } else {
            self.step = Step::Ending {
                first: first.or(Some(now)),
                next: after(now, ENDING_DELAY),
            };
            self.aimed_at = self.profile.ending_loadout;
            if let Some(point) = self.aimed_at.and_then(|slot| self.profile.point(slot)) {
                self.core.push(Action::MoveMouse(point));
                self.click(point, now);
            }
        }
        true
    }

    fn end_ending(&mut self, result: EndingResult, now: Instant) {
        self.ending = Some(result);
        self.step = Step::EndingClicks {
            left: 0,
            next: after(now, self.ending_wait(0)),
        };
    }

    fn is_quick(&self) -> bool {
        self.profile.menu.inventory_watch.is_some()
    }

    /// The wait before an ending click, with this many left including it, or
    /// before closing the inventory.
    fn ending_wait(&self, left: u32) -> Duration {
        let close = if left == 0 {
            self.profile.close_delay.min(MAX_WAIT)
        } else {
            Duration::ZERO
        };
        if self.is_quick() {
            return self.click_delay() + close;
        }
        if left == 0 {
            return close;
        }
        let done = self.profile.ending_clicks.saturating_sub(left);
        let index = usize::try_from(done).unwrap_or(usize::MAX);
        let [.., last] = ENDING_WAITS;
        Duration::from_millis(ENDING_WAITS.get(index).copied().unwrap_or(last))
    }

    fn settle_inventory(&mut self, now: Instant) {
        self.step = Step::InventorySettle {
            until: after(now, self.profile.menu.inventory_settle),
        };
    }

    /// Takes the answer to a look for the open inventory.
    fn see_inventory(&mut self, id: u64, matching: u32, now: Instant) {
        if let Step::InventoryWatch { sample, .. } = &mut self.step {
            if *sample == Some(id) {
                *sample = None;
                if matching >= INVENTORY_POINTS {
                    self.settle_inventory(now);
                }
            }
        }
    }

    /// One pass of the clicking step. Returns true if something changed.
    fn click_step(&mut self, next: Instant, now: Instant) -> bool {
        if self.next_sample.is_some_and(|at| now >= at) {
            if let Some(point) = self.profile.watch_point {
                self.core.request_sample(SampleArea::Pixel(point));
            }
            self.next_sample = Some(after(now, self.profile.watch_interval.max(MIN_STEP)));
        }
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
        if self.on_ending && self.paced() {
            self.end_clicking(now, next);
            return true;
        }
        if self.pending != Pending::Nothing {
            return self.pending_step(now);
        }
        if now < self.click_due(next) {
            return false;
        }
        let slot = self.next_slot();
        self.aimed_at = slot;
        if self.on_ending {
            self.ending_clicks = self.ending_clicks.saturating_add(1);
        }
        self.step = Step::Clicking {
            next: after(now, self.click_delay()),
        };
        if let Some(point) = slot.and_then(|slot| self.profile.point(slot)) {
            if self.profile.hover_confirm {
                self.pending = Pending::Hover {
                    point,
                    before: None,
                    sample: None,
                    sample_at: now,
                    until: after(now, HOVER_LIMIT),
                };
            } else {
                self.core.push(Action::MoveMouse(point));
                self.click(point, now);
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
        after(now, self.profile.menu.key_hold)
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
        let (reason, start) = match self.ending {
            _ if self.timed_out => (EndReason::TimedOut, "Swap ran out of time."),
            Some(EndingResult::NotSent | EndingResult::NotConfirmed) => (
                EndReason::TimedOut,
                "Swap done, but the ending loadout is not confirmed.",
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
            Step::InventoryDown { until } if now >= until => {
                self.core.release(menu.inventory_key);
                match menu.inventory_watch {
                    Some(limit) => {
                        self.step = Step::InventoryWatch {
                            sample: None,
                            sample_at: now,
                            until: after(now, limit),
                        };
                    }
                    None => self.settle_inventory(now),
                }
                true
            }
            Step::InventoryWatch { until, .. } if now >= until => {
                self.settle_inventory(now);
                true
            }
            Step::InventoryWatch {
                sample: None,
                sample_at,
                until,
            } if now >= sample_at => {
                self.step = Step::InventoryWatch {
                    sample: Some(self.core.request_sample(SampleArea::Inventory)),
                    sample_at: after(now, INVENTORY_CHECK),
                    until,
                };
                true
            }
            Step::InventorySettle { until } if now >= until => {
                self.press_loadout_key(menu.loadout_presses, now);
                true
            }
            Step::LoadoutDown { left, until } if now >= until => {
                self.core.release(menu.loadout_key);
                self.step = Step::LoadoutGap {
                    left,
                    until: after(now, menu.loadout_key_gap),
                };
                true
            }
            Step::LoadoutGap { left, until } if now >= until => {
                self.press_loadout_key(left, now);
                true
            }
            Step::LoadoutSettle { until } if now >= until => {
                self.begin_clicking(now);
                true
            }
            Step::LoadoutWatch { until, .. } if now >= until => {
                self.no_mark = true;
                self.begin_clicking(now);
                true
            }
            Step::LoadoutWatch {
                mark,
                sample: None,
                sample_at,
                until,
            } if now >= sample_at => {
                self.step = Step::LoadoutWatch {
                    mark,
                    sample: Some(self.core.request_sample(SampleArea::Pixel(mark))),
                    sample_at: after(now, MARK_CHECK),
                    until,
                };
                true
            }
            Step::Ending { first, next } => self.ending_step(first, next, now),
            Step::EndingClicks { .. } if self.pending != Pending::Nothing => self.pending_step(now),
            Step::EndingClicks { left, next } if now >= next => {
                if left > 0 {
                    let wait = self.ending_wait(left - 1);
                    self.step = Step::EndingClicks {
                        left: left - 1,
                        next: after(now, wait),
                    };
                    let slot = self.profile.ending_loadout;
                    if let Some(point) = slot.and_then(|slot| self.profile.point(slot)) {
                        self.core.push(Action::MoveMouse(point));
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

    fn press_loadout_key(&mut self, left: u8, now: Instant) {
        self.step = if left > 0 {
            Step::LoadoutDown {
                left: left - 1,
                until: self.press_for(self.profile.menu.loadout_key, now),
            }
        } else if let Some(mark) = self.profile.menu.open_mark {
            Step::LoadoutWatch {
                mark,
                sample: None,
                sample_at: now,
                until: after(now, MARK_LIMIT),
            }
        } else {
            Step::LoadoutSettle {
                until: after(now, self.profile.menu.loadout_settle),
            }
        };
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        while self.advance(now) {}
        self.core.take()
    }

    /// Takes the colour of the mark on the page.
    fn see_mark(&mut self, id: u64, color: Rgb, now: Instant) {
        if let Step::LoadoutWatch { sample, .. } = &mut self.step {
            if *sample == Some(id) {
                *sample = None;
                if color.r.min(color.g).min(color.b) >= MARK_BRIGHT {
                    self.begin_clicking(now);
                }
            }
        }
    }

    fn see_color(&mut self, color: Rgb, now: Instant) {
        let Some(last) = self.last_color else {
            self.last_color = Some(color);
            return;
        };
        if color.difference(last) <= self.profile.watch_tolerance {
            return;
        }
        self.last_color = Some(color);
        self.changed_since_click = true;
        // A swap needs a click, so a fading icon cannot count more than once.
        let expected = !self.on_ending || self.ending_clicks > 0;
        if expected && self.confirmed < self.clicks {
            self.confirmed += 1;
            self.show_progress(now);
        }
    }
}

impl Macro for SwapMacro {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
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
        self.position = 0;
        self.clicks = 0;
        self.confirmed = 0;
        self.sent = 0;
        self.pending = Pending::Nothing;
        self.on_ending = false;
        self.ending_clicks = 0;
        self.changed_since_click = false;
        self.last_color = None;
        self.next_sample = None;
        self.clicking_since = None;
        self.clicking_until = None;
        self.elapsed = Duration::ZERO;
        self.timed_out = false;
        self.no_mark = false;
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
        self.slow = false;
        self.ending = None;

        self.core.begin("Opening loadouts");
        self.hold_ports();
        let until = self.press_for(self.profile.menu.inventory_key, now);
        self.step = Step::InventoryDown { until };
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
        if let (Step::LoadoutWatch { .. }, Event::PixelSample { id, color }) = (self.step, event) {
            if self.core.accept_sample(*id) {
                self.see_mark(*id, *color, now);
            }
            return self.run(now);
        }
        let watching = matches!(self.step, Step::InventoryWatch { .. });
        if !watching && !matches!(self.step, Step::Clicking { .. }) {
            return self.core.take();
        }
        match *event {
            Event::BorderSample { id, white } if watching && self.core.accept_sample(id) => {
                self.see_inventory(id, white, now);
            }
            _ if watching => return self.core.take(),
            Event::PixelSample { id, color } if self.core.accept_sample(id) => {
                if !self.see_flash(id, color) {
                    self.see_color(color, now);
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
            Step::Clicking { .. } if matches!(self.pending, Pending::Down { .. }) => {
                self.pending_deadline()
            }
            Step::Clicking { next } => [
                Some(self.pending_deadline().unwrap_or(self.click_due(next))),
                self.next_sample,
                self.clicking_until,
            ]
            .into_iter()
            .flatten()
            .min(),
            Step::EndingClicks { next, .. } => Some(self.pending_deadline().unwrap_or(next)),
            Step::Ending { first, next } => Some(
                self.pending_deadline()
                    .unwrap_or_else(|| self.ending_due(first, next)),
            ),
            Step::InventoryWatch {
                sample,
                sample_at,
                until,
            }
            | Step::LoadoutWatch {
                sample,
                sample_at,
                until,
                ..
            } => Some(if sample.is_none() {
                until.min(sample_at)
            } else {
                until
            }),
            Step::InventoryDown { until }
            | Step::InventorySettle { until }
            | Step::LoadoutDown { until, .. }
            | Step::LoadoutGap { until, .. }
            | Step::LoadoutSettle { until }
            | Step::CloseDown { until }
            | Step::HoldUploads { until }
            | Step::HoldDownloads { until } => Some(until),
        }
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
