//! Loadout swap macro.
//!
//! Holds the chosen ports, opens the loadouts menu, clicks through loadouts
//! until the end condition, finishes on the ending loadout, closes the
//! inventory and then releases the ports.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{
    after, Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Point, Port,
    Rgb, SampleArea, SizeMatch, Status, MAX_WAIT,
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
/// Waits before each of the ending clicks, in ms. Further ones use the last.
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
    /// Once the game has sent this many loadouts (outgoing 7500 packets), or
    /// when the time is up.
    Sent {
        /// Loadouts to send.
        count: u32,
        /// Time limit ("At most").
        at_most: Duration,
    },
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
    /// Click order.
    pub order: SwapOrder,
    /// When to stop.
    pub end_on: EndOn,
    /// Time between clicks.
    pub click_delay: Duration,
    /// How long the button is held down for each click.
    pub click_hold: Duration,
    /// Move to a slot and wait up to 60 ms for its border to turn white before
    /// clicking. Not used for the ending clicks.
    pub hover_confirm: bool,
    /// Click again until the slot flashes white, for up to 300 ms. Not used for
    /// the ending clicks.
    pub equip_confirm: bool,
    /// Before each click, wait for the previous swap to show at the watch point.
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
    /// Which outgoing 7500 packets count as a sent loadout.
    pub sent_match: SizeMatch,
    /// Slot to finish on, or `None`.
    pub ending_loadout: Option<u8>,
    /// Clicks on the ending loadout after the sequence. They have their own
    /// waits, except with QuickSwap.
    pub ending_clicks: u32,
    /// With [`EndOn::Swaps`], keep the last counted swap for the ending loadout.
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
            sent_match: SizeMatch::Any,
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
    Clicking {
        next: Instant,
    },
    EndingClicks {
        left: u32,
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
            EndOn::Sent { .. } => self.sent,
            EndOn::Time { .. } => self.clicks,
        }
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
            Some(target) => format!("Swaps {} / {target}, {seconds:.1} s", self.done()),
            None => format!("Swaps {}, {seconds:.1} s", self.done()),
        }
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
            && (self.profile.advanced_delay || matches!(self.profile.end_on, EndOn::Swaps { .. }))
    }

    /// When the next click may happen. It waits a little longer for the first
    /// colour reading and, with advanced delay, for the last swap to register.
    fn click_due(&self, next: Instant) -> Instant {
        let needs_color = self.watching() && self.last_color.is_none();
        let needs_change = self.profile.advanced_delay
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
        let confirm = self.profile.equip_confirm && matches!(self.step, Step::Clicking { .. });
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
        self.step = Step::EndingClicks { left, next };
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
        if self.pending != Pending::Nothing {
            return self.pending_step(now);
        }
        if now < self.click_due(next) {
            return false;
        }
        let slot = self.next_slot();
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
        let summary = self.summary(now);
        if self.timed_out {
            self.finish(
                EndReason::TimedOut,
                format!("Swap ran out of time. {summary}"),
            );
        } else {
            self.finish(EndReason::Completed, format!("Swap done. {summary}"));
        }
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
            Event::Packet {
                port: Port::P7500,
                direction: Direction::Up,
                size,
                ..
            } if self.clicks > 0 && self.profile.sent_match.matches(size) => {
                self.sent = self.sent.saturating_add(1);
                self.show_progress(now);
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
            Step::Clicking { next } => [
                Some(self.pending_deadline().unwrap_or(self.click_due(next))),
                self.next_sample,
                self.clicking_until,
            ]
            .into_iter()
            .flatten()
            .min(),
            Step::EndingClicks { next, .. } => Some(self.pending_deadline().unwrap_or(next)),
            Step::InventoryWatch {
                sample,
                sample_at,
                until,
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
