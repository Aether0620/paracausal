//! 75 Damage: swaps between Duality and Lorentz Driver with 7500 held, and
//! shoots just before 7500 lets go.
//!
//! One round: open the inventory, equip Duality, tick 7500 as soon as it is, click
//! Lorentz Driver, close the inventory, aim, shoot, untick 7500. The game only hears of
//! the swap after the shot. The first round ticks 7500 at the start.
//!
//! Only the first round looks at the screen: for what is equipped, for the other gun,
//! and for whether Duality was equipped. After its click on Lorentz Driver the two guns
//! take turns in the slot and in one place beside it. So later rounds click that place
//! twice, and wait as long as the first one had to look.
//!
//! The steps, their order and their times are those of preview 3, which works in the
//! game. Later versions checked more and ticked later, and weapon models stopped
//! loading after a few rounds. Why is not known, so nothing may be added from the tick
//! on; `tests/damage75.rs` has the whole list of actions.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::guns::{Gun, GunIcon, GunSearch, GunSeen, GunsSeen, WHOLE_MIN};
use crate::image::{Area, ImageArea, ScreenImage};
use crate::types::{
    after, Action, Direction, EndReason, Event, Input, Macro, Module, MouseButton, Port, Status,
};

const HOLD_7500: Module = Module::Block(Port::P7500, Direction::Down);
const UL_3074: Module = Module::Block(Port::P3074, Direction::Up);
const LEFT: Input = Input::Mouse(MouseButton::Left);
const RIGHT: Input = Input::Mouse(MouseButton::Right);

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

/// Shorter runs are not stopped by the hotkey.
const MIN_RUN: Duration = ms(500);
/// How long the inventory key is held.
const KEY_HOLD: Duration = ms(30);
/// Between two looks at the screen, and between two after a click.
const LOOK: Duration = ms(10);
const LOOK_AGAIN: Duration = ms(20);
/// While the mouse has to stay somewhere, it is put back this often.
const HOVER: Duration = ms(25);
/// How long to look for a gun.
const GIVE_UP: Duration = ms(3000);
/// Neither gun in the slot for this long: it may be another one, so look beside it.
const OTHER_GUN: Duration = ms(1000);
/// How long to look for Duality then.
const OTHER_GIVE_UP: Duration = ms(1000);
/// Nothing was seen of the slot for this long: the key press may have been missed.
const PRESS_AGAIN: Duration = ms(1500);
/// When to look for a covered icon, in the slot and beside it.
const COVERED_SLOT: Duration = ms(750);
const COVERED_GUNS: Duration = ms(250);
/// How long the mouse rests on the slot, and on a gun before and after a click.
const ON_SLOT: Duration = ms(250);
const ON_GUN: Duration = ms(150);
/// How long the mouse rests on a gun to see whether the click worked, and when to
/// click again.
const AFTER_CLICK: Duration = ms(600);
const CLICK_AGAIN: Duration = ms(1000);
const BEFORE_CLICK: Duration = ms(35);
const CLICK: Duration = ms(25);
/// The menu takes this long to close.
const CLOSING: Duration = ms(450);
const SHOT: Duration = ms(100);
const AFTER_SHOT: Duration = ms(350);
/// From the shot until 7500, and 3074 upload, let go.
const RELEASE_7500: Duration = ms(50);
const RELEASE_3074: Duration = ms(750);

/// How long later rounds wait where the first one looked: as long as that took and
/// `margin` more, within limits.
struct Wait {
    margin: Duration,
    least: Duration,
    most: Duration,
}

impl Wait {
    fn after(&self, measured: Duration) -> Duration {
        (measured + self.margin).clamp(self.least, self.most)
    }
}

/// From the inventory key coming up until the slot shows.
const OPENING: Wait = Wait {
    margin: ms(100),
    least: ms(250),
    most: ms(1000),
};
/// The same if it is not known, because another gun was in the slot.
const OPENING_UNKNOWN: Duration = ms(600);
/// Until the guns beside the slot show, after [`ON_SLOT`].
const FINDING: Wait = Wait {
    margin: ms(50),
    least: ms(50),
    most: ms(500),
};
/// Until Duality is equipped, after [`AFTER_CLICK`]. A run that starts with Duality
/// does not measure it, and uses the least.
const EQUIPPING: Wait = Wait {
    margin: ms(50),
    least: ms(150),
    most: ms(500),
};

/// Limits for [`Damage75Config::untick_after`].
pub const MIN_UNTICK_AFTER: Duration = ms(700);
pub const MAX_UNTICK_AFTER: Duration = ms(3000);

/// 75 Damage settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage75Config {
    /// The key that opens and closes the inventory. F1 by default.
    pub inventory: Input,
    /// The looks of Duality: a picture that the user took, if there is one, and then
    /// the official icons, one per ornament. The macro does not start without any.
    pub duality: Vec<GunIcon>,
    /// The same for Lorentz Driver.
    pub lorentz: Vec<GunIcon>,
    /// From the inventory key coming up, which closes the inventory, until 7500
    /// unticks. 1500 ms by default. Kept from [`MIN_UNTICK_AFTER`] to
    /// [`MAX_UNTICK_AFTER`]. The shot comes 50 ms before that.
    pub untick_after: Duration,
}

impl Damage75Config {
    /// From the closed inventory to the shot.
    fn aim(&self) -> Duration {
        self.untick_after.clamp(MIN_UNTICK_AFTER, MAX_UNTICK_AFTER) - CLOSING - RELEASE_7500
    }
}

impl Default for Damage75Config {
    fn default() -> Self {
        Self {
            inventory: Input::Key(0x70),
            duality: Vec::new(),
            lorentz: Vec::new(),
            untick_after: ms(1500),
        }
    }
}

/// What to do once the mouse has rested somewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// Go on with the guns beside the slot.
    Find,
    Click(Click),
    /// See whether Duality is gone from there.
    Check,
    /// Close the inventory.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    /// On Duality, so that it is equipped first.
    Duality,
    /// The same again, because the first did nothing.
    DualityAgain,
    /// On Lorentz Driver, with 7500 ticked.
    Lorentz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    /// Until the hotkey comes up.
    KeyUp,
    /// The inventory key is down.
    Opening {
        until: Instant,
    },
    /// A later round waits for the inventory.
    Opened {
        until: Instant,
    },
    /// Looking for the equipped gun.
    Slot {
        since: Instant,
    },
    /// The mouse rests on a gun.
    Hover {
        at: Area,
        until: Instant,
        then: Then,
    },
    /// Looking for a gun that is not equipped.
    Guns {
        since: Instant,
        gun: Gun,
    },
    /// The mouse is about to press.
    Aimed {
        at: Area,
        until: Instant,
        click: Click,
    },
    /// The mouse button is down.
    Clicked {
        at: Area,
        until: Instant,
        click: Click,
    },
    /// Waiting for Duality to leave its place after the first click at `since`.
    Leaving {
        at: Area,
        since: Instant,
    },
    /// The inventory key is down.
    Closing {
        until: Instant,
    },
    Closed {
        until: Instant,
    },
    Aiming {
        until: Instant,
    },
    Shooting {
        until: Instant,
    },
    Shot {
        until: Instant,
    },
}

/// What a look at the screen found.
#[derive(Debug, Clone, Copy)]
struct Found {
    gun: Gun,
    at: Area,
    look: usize,
    /// Found by the visible parts, which is less certain.
    covered: bool,
}

impl Found {
    /// Whether two looks in a row show the same.
    fn confirms(self, before: Found) -> bool {
        let far = if self.covered || before.covered { 6 } else { 2 };
        let (a, b) = (self.at.center(), before.at.center());
        self.gun == before.gun && a.x.abs_diff(b.x) <= far && a.y.abs_diff(b.y) <= far
    }
}

/// What later rounds know from the first one.
#[derive(Debug, Clone, Copy)]
struct Places {
    slot: Area,
    /// Where the gun is that is not equipped.
    gun: Area,
}

/// The 75 Damage macro. Runs until it is stopped.
///
/// It can hold the inventory key for another 30 ms after it has ended, to close
/// the inventory: keep polling it at [`Macro::next_deadline`]. A second
/// [`Macro::cancel`] lets go of the key at once.
#[derive(Debug)]
pub struct Damage75 {
    core: Core,
    config: Damage75Config,
    /// The looks of Duality and Lorentz Driver, and those that have matched in this
    /// run. Then only those are looked for.
    icons: Arc<[Vec<GunIcon>; 2]>,
    looks: [Option<usize>; 2],
    step: Step,
    started: Option<Instant>,
    shots: u32,
    /// After an opening press and whenever a gun shows. Not after a second press
    /// for the same opening: that may just as well have closed it.
    inventory_open: bool,
    /// Where the slot is, and which of the two guns is in it.
    slot: Option<Area>,
    equipped: Option<Gun>,
    /// From the first click on Lorentz Driver on. Then nothing is looked at any more.
    places: Option<Places>,
    /// How long later rounds wait, see [`OPENING`], [`FINDING`] and [`EQUIPPING`].
    opening: Duration,
    finding: Duration,
    equipping: Duration,
    /// The best similarity of each gun in this step, in thousandths.
    scores: [i32; 2],

    /// The request that is being answered, and whether a covered icon counts.
    look: Option<(u64, bool)>,
    /// The next look, or the next time the mouse is put back.
    next: Option<Instant>,
    /// The screen could not be read last time.
    blind: bool,
    /// To be confirmed by the next look.
    unsure: Option<Found>,
    /// Where the guns were found beside the slot.
    beside: [Option<Found>; 2],
    /// The first click on Duality, and whether there was a second one.
    clicked_at: Option<Instant>,
    clicked_again: bool,

    release_7500: Option<Instant>,
    release_3074: Option<Instant>,
    /// When the key comes up that closes the inventory after the end.
    key_up: Option<Instant>,
}

impl Damage75 {
    /// Creates an idle macro.
    pub fn new(config: Damage75Config) -> Self {
        Self {
            core: Core::new(),
            icons: Arc::new([config.duality.clone(), config.lorentz.clone()]),
            looks: [None, None],
            config,
            step: Step::Idle,
            started: None,
            shots: 0,
            inventory_open: false,
            slot: None,
            equipped: None,
            places: None,
            opening: OPENING_UNKNOWN,
            finding: FINDING.least,
            equipping: EQUIPPING.least,
            scores: [0, 0],
            look: None,
            next: None,
            blind: false,
            unsure: None,
            beside: [None, None],
            clicked_at: None,
            clicked_again: false,
            release_7500: None,
            release_3074: None,
            key_up: None,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: Damage75Config) -> bool {
        if self.core.running() || self.key_up.is_some() {
            return false;
        }
        self.icons = Arc::new([config.duality.clone(), config.lorentz.clone()]);
        self.config = config;
        true
    }

    /// The hotkey went down or up. Down starts the macro, or stops it if it has
    /// been running for at least 500 ms; earlier presses are ignored. After a
    /// start it waits for the key to come up before it does anything in the
    /// game, so always report that too. [`Macro::start`] is for a start without
    /// a key and does not wait.
    pub fn hotkey(&mut self, down: bool, now: Instant) -> Vec<Action> {
        if !down {
            if self.step == Step::KeyUp {
                self.open(true, now);
            }
        } else if !self.core.running() {
            self.begin(now);
        } else if self.started.is_some_and(|start| now >= start + MIN_RUN) {
            self.finish(EndReason::Cancelled, "75 Damage stopped.", now);
        }
        self.run(now)
    }

    fn begin(&mut self, now: Instant) {
        self.release_key();
        let missing = match (self.icons[0].is_empty(), self.icons[1].is_empty()) {
            (false, false) => None,
            (true, false) => Some("Duality"),
            (false, true) => Some("Lorentz Driver"),
            (true, true) => Some("Duality and one of Lorentz Driver"),
        };
        if let Some(missing) = missing {
            let text = format!("75 Damage needs a picture of {missing}. Save it first.");
            self.core.end(EndReason::NotConfigured, text);
        } else if self.core.focused() != Some(true) {
            let text = "75 Damage not run: Destiny is not in front.";
            self.core.end(EndReason::FocusLost, text);
        } else {
            self.core.begin("75 Damage");
            self.step = Step::KeyUp;
            self.started = Some(now);
            self.shots = 0;
            self.looks = [None, None];
            self.slot = None;
            self.equipped = None;
            self.places = None;
            self.opening = OPENING_UNKNOWN;
            self.finding = FINDING.least;
            self.equipping = EQUIPPING.least;
            self.beside = [None, None];
            self.tick();
        }
    }

    fn finish(&mut self, reason: EndReason, text: impl Into<String>, now: Instant) {
        // Also if it was the user who ticked it. This sends what is held.
        self.core.set_module_for_good(HOLD_7500, false);
        self.core.end(reason, text);
        self.step = Step::Idle;
        self.started = None;
        self.look = None;
        self.release_7500 = None;
        self.release_3074 = None;
        if std::mem::take(&mut self.inventory_open) && self.core.focused() == Some(true) {
            self.core.press_if_up(self.config.inventory);
            self.key_up = Some(after(now, KEY_HOLD));
        }
    }

    /// Lets go of the key that closes the inventory after the end.
    fn release_key(&mut self) {
        if self.key_up.take().is_some() {
            self.core.release(self.config.inventory);
        }
    }

    // ---- Ports ----

    fn tick(&mut self) {
        // The last shot is normally over long ago.
        if self.release_7500.is_some() {
            self.untick();
        }
        self.free_3074();
        // Before the block, so that nothing is thrown away.
        self.core.set_module(Module::Buffering(Port::P7500), true);
        self.core.set_module(HOLD_7500, true);
    }

    fn untick(&mut self) {
        self.release_7500 = None;
        self.core.set_module(HOLD_7500, false);
    }

    /// Blocks 3074 upload now, and lets go of 7500 and then of 3074 later.
    fn let_go(&mut self, now: Instant) {
        if !self.core.module(UL_3074) {
            self.core.set_module(Module::Buffering(Port::P3074), true);
            self.core.set_module(UL_3074, true);
            self.release_3074 = Some(after(now, RELEASE_3074));
        }
        self.release_7500 = Some(after(now, RELEASE_7500));
    }

    fn free_3074(&mut self) {
        if self.release_3074.take().is_some() {
            // Does nothing if the user has switched it since.
            self.core.restore(UL_3074);
            self.core.restore(Module::Buffering(Port::P3074));
        }
    }

    // ---- Steps ----

    /// Presses the inventory key, for the first time or for a second try.
    fn open(&mut self, first: bool, now: Instant) {
        self.core.press_if_up(self.config.inventory);
        self.inventory_open = first;
        self.look = None;
        let until = after(now, KEY_HOLD);
        self.step = Step::Opening { until };
    }

    fn look_for(&mut self, step: Step, first: Instant) {
        self.step = step;
        self.look = None;
        self.blind = false;
        self.unsure = None;
        self.scores = [0, 0];
        self.next = Some(first);
    }

    fn hover(&mut self, at: Area, time: Duration, then: Then, now: Instant) {
        self.core.push(Action::MoveMouse(at.center()));
        self.next = Some(after(now, HOVER));
        let until = after(now, time);
        self.step = Step::Hover { at, until, then };
    }

    fn hovered(&mut self, at: Area, then: Then, now: Instant) {
        match then {
            Then::Find => {
                if let Some(places) = self.places {
                    self.hover(places.gun, ON_GUN, Then::Click(Click::Duality), now);
                    return;
                }
                if self.equipped == Some(Gun::Duality) {
                    self.tick();
                }
                let gun = self.equipped.map_or(Gun::Duality, Gun::other);
                self.look_for(Step::Guns { since: now, gun }, now);
            }
            Then::Click(click) => {
                self.core.push(Action::MoveMouse(at.center()));
                let until = after(now, BEFORE_CLICK);
                self.step = Step::Aimed { at, until, click };
            }
            Then::Check if self.places.is_some() => self.duality_equipped(at, now),
            Then::Check => {
                let since = self.clicked_at.unwrap_or(now);
                self.look_for(Step::Leaving { at, since }, now);
            }
            Then::Close => {
                self.core.press_if_up(self.config.inventory);
                self.inventory_open = false;
                let until = after(now, KEY_HOLD);
                self.step = Step::Closing { until };
            }
        }
    }

    fn clicked(&mut self, at: Area, click: Click, now: Instant) {
        match click {
            Click::Duality => {
                self.clicked_at = Some(now);
                let wait = self.places.map_or(Duration::ZERO, |_| self.equipping);
                self.hover(at, AFTER_CLICK + wait, Then::Check, now);
            }
            Click::DualityAgain => {
                let since = self.clicked_at.unwrap_or(now);
                self.look_for(Step::Leaving { at, since }, after(now, LOOK_AGAIN));
            }
            Click::Lorentz => {
                self.places = self.slot.map(|slot| Places { slot, gun: at });
                self.hover(at, ON_GUN, Then::Close, now);
            }
        }
    }

    /// The slot shows this gun, `opening` after the key came up.
    fn equipped(&mut self, gun: Gun, at: Area, opening: Duration, now: Instant) {
        self.inventory_open = true;
        self.slot = Some(at);
        self.equipped = Some(gun);
        self.opening = OPENING.after(opening);
        if gun == Gun::Lorentz {
            self.untick();
        }
        self.hover(at, ON_SLOT, Then::Find, now);
    }

    /// Duality has left `at`. What was equipped is there now: Lorentz Driver, or a
    /// third gun, and then Lorentz Driver is still where it was found.
    fn duality_equipped(&mut self, at: Area, now: Instant) {
        self.look = None;
        if let (None, Some(clicked)) = (self.places, self.clicked_at) {
            let took = now.saturating_duration_since(clicked + AFTER_CLICK);
            self.equipping = EQUIPPING.after(took);
        }
        self.tick();
        let lorentz = self.beside[Gun::Lorentz as usize].map_or(at, |found| found.at);
        self.hover(lorentz, ON_GUN, Then::Click(Click::Lorentz), now);
    }

    // ---- Looking ----

    /// Asks for a picture, if it is time for one and none is on its way.
    fn ask(&mut self, now: Instant) {
        if self.look.is_some() || self.next.is_none_or(|next| now < next) {
            return;
        }
        let (area, covered, pause) = match self.step {
            Step::Slot { since } => (ImageArea::EnergySlot, now >= since + COVERED_SLOT, LOOK),
            Step::Guns { since, .. } => {
                // This keeps the other guns on the screen.
                if let Some(slot) = self.slot {
                    self.core.push(Action::MoveMouse(slot.center()));
                }
                (ImageArea::EnergyGuns, now >= since + COVERED_GUNS, LOOK)
            }
            Step::Leaving { .. } => {
                let covered = self.beside[Gun::Duality as usize].is_some_and(|found| found.covered);
                (ImageArea::EnergyGuns, covered, LOOK_AGAIN)
            }
            _ => return,
        };
        self.look = Some((self.core.request_image(area), covered));
        self.next = Some(after(now, pause));
    }

    fn search(&mut self, image: &Arc<ScreenImage>, covered: bool) {
        if self.slot.is_none() {
            self.slot = ImageArea::EnergyIcon.area(image.game());
        }
        let (part, only, near) = match self.step {
            Step::Slot { .. } => (ImageArea::EnergySlot, None, None),
            Step::Guns { gun, .. } => (ImageArea::EnergyGuns, Some(gun), None),
            Step::Leaving { at, .. } => (ImageArea::EnergyGuns, Some(Gun::Duality), Some(at)),
            _ => return,
        };
        let id = self.core.search_image(GunSearch {
            image: Arc::clone(image),
            part,
            icons: Arc::clone(&self.icons),
            looks: self.looks,
            only,
            near,
            covered,
        });
        self.look = Some((id, covered));
    }

    /// Takes the result of a look. `None` if the screen could not be read.
    fn seen(&mut self, seen: Option<GunsSeen>, now: Instant) {
        self.look = None;
        self.blind = seen.is_none();
        if let Some(seen) = &seen {
            for (best, gun) in self.scores.iter_mut().zip([seen.duality, seen.lorentz]) {
                *best = gun.score.max(*best);
            }
        }
        let best = seen.and_then(|seen| {
            let guns = [(Gun::Duality, seen.duality), (Gun::Lorentz, seen.lorentz)];
            let found = |(gun, GunSeen { score, look, area })| {
                let covered = seen.covered;
                let found = |at| Found {
                    gun,
                    at,
                    look,
                    covered,
                };
                area.map(|at| (score, found(at)))
            };
            let wanted = |(gun, _): &(Gun, GunSeen)| match self.step {
                Step::Guns { gun: wanted, .. } => *gun == wanted,
                Step::Leaving { .. } => *gun == Gun::Duality,
                _ => true,
            };
            let all = guns.into_iter().filter(wanted).filter_map(found);
            all.max_by_key(|(score, _)| *score).map(|(_, found)| found)
        });
        let before = self.unsure.take();
        match self.step {
            Step::Slot { since } => {
                let Some(found) = best else {
                    if let (Some(slot), false) = (self.slot, self.blind) {
                        if now >= since + OTHER_GUN {
                            // For the swap to Duality.
                            self.untick();
                            self.hover(slot, ON_SLOT, Then::Find, now);
                        }
                    }
                    return;
                };
                if found.covered && !before.is_some_and(|before| found.confirms(before)) {
                    self.unsure = Some(found);
                    return;
                }
                self.remember(found);
                let opening = now.saturating_duration_since(since);
                self.equipped(found.gun, found.at, opening, now);
            }
            Step::Guns { since, gun } => {
                let in_slot = |found: &Found| self.slot.is_some_and(|slot| found.at.overlaps(slot));
                let other = self.equipped.is_none();
                let wanted = |found: &Found| other || !in_slot(found);
                let Some(found) = best.filter(wanted) else {
                    return;
                };
                if !before.is_some_and(|before| found.confirms(before)) {
                    self.unsure = Some(found);
                    return;
                }
                let late = in_slot(&found);
                self.remember(found);
                if late {
                    // The inventory was only slow to open.
                    self.equipped(gun, found.at, OPENING.most, now);
                    return;
                }
                self.inventory_open = true;
                let took = FINDING.after(now.saturating_duration_since(since));
                self.finding = self.finding.max(took);
                self.beside[gun as usize] = Some(found);
                self.clicked_again = false;
                let (at, click) = match (gun, self.beside[Gun::Duality as usize]) {
                    (Gun::Duality, _) if other => {
                        // Lorentz Driver has to be there as well.
                        let gun = Gun::Lorentz;
                        self.look_for(Step::Guns { since: now, gun }, now);
                        return;
                    }
                    (Gun::Lorentz, Some(duality)) if other => (duality.at, Click::Duality),
                    (Gun::Duality, _) => (found.at, Click::Duality),
                    (Gun::Lorentz, _) => (found.at, Click::Lorentz),
                };
                self.hover(at, ON_GUN, Then::Click(click), now);
            }
            Step::Leaving { at, since } => {
                // Not knowing is not the same as gone.
                let there = best.is_some_and(|found| found.at.overlaps(at));
                if !there && !self.blind {
                    self.duality_equipped(at, now);
                } else if now >= since + CLICK_AGAIN && !self.clicked_again {
                    self.clicked_again = true;
                    self.hovered(at, Then::Click(Click::DualityAgain), now);
                }
            }
            _ => {}
        }
    }

    /// Only looks for this look of the gun from now on.
    fn remember(&mut self, found: Found) {
        if !found.covered {
            self.looks[found.gun as usize] = Some(found.look);
        }
    }

    /// The best similarity of this gun in this step.
    fn best(&self, gun: Gun) -> String {
        #[allow(clippy::cast_possible_truncation)]
        let needed = (WHOLE_MIN * 100.0).round() as i32;
        let score = self.scores[gun as usize].max(0) / 10;
        format!(
            "best match {} with {score} %, {needed} % needed",
            gun.name()
        )
    }

    /// When a look takes too long.
    fn limit(&self) -> Option<Instant> {
        Some(match self.step {
            Step::Slot { since } => since + PRESS_AGAIN,
            Step::Guns { since, .. } if self.nothing_seen() => since + OTHER_GIVE_UP,
            Step::Guns { since, .. } | Step::Leaving { since, .. } => since + GIVE_UP,
            _ => return None,
        })
    }

    /// Whether neither gun has shown yet, so that the inventory may be closed.
    fn nothing_seen(&self) -> bool {
        let beside = self.beside[Gun::Duality as usize].is_some();
        self.equipped.is_none() && !beside && self.unsure.is_none()
    }

    /// Gives up on a look that takes too long.
    fn too_long(&mut self, now: Instant) {
        if self.limit().is_none_or(|limit| now < limit) {
            return;
        }
        let missing = match self.step {
            Step::Leaving { at, .. } => {
                // Perhaps it only looks as if it is still there.
                self.core.say(
                    "75 Damage: Duality may not be equipped, the click on it did not \
                     show. Going on.",
                );
                self.duality_equipped(at, now);
                return;
            }
            Step::Guns { gun, .. } if !self.nothing_seen() => Some(gun),
            _ if self.inventory_open => {
                self.open(false, now);
                return;
            }
            _ => None,
        };
        let what = match missing {
            _ if self.blind => "the screen could not be read. Make sure that Destiny is \
                                visible, then start it again"
                .to_owned(),
            None => format!(
                "no Duality or Lorentz Driver in the energy slot and no Duality beside it, or \
                 the inventory did not open ({}). Equip Duality or Lorentz Driver first, and \
                 check the inventory key",
                self.best(Gun::Duality)
            ),
            Some(gun) => format!(
                "{name} not found in the inventory ({}). Put {name} on this character, or \
                 take a picture of it under Modules > 75 Damage",
                self.best(gun),
                name = gun.name()
            ),
        };
        let text = format!("75 Damage stopped: {what}.");
        self.finish(EndReason::TimedOut, text, now);
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        if self.key_up.is_some_and(|at| now >= at) {
            self.release_key();
        }
        loop {
            if self.release_7500.is_some_and(|at| now >= at) {
                self.untick();
            }
            if self.release_3074.is_some_and(|at| now >= at) {
                self.free_3074();
            }
            match self.step {
                Step::Opening { until } if now >= until => {
                    self.core.release(self.config.inventory);
                    if self.places.is_some() {
                        let until = after(now, self.opening);
                        self.step = Step::Opened { until };
                    } else {
                        self.look_for(Step::Slot { since: now }, now);
                    }
                }
                Step::Opened { until } if now >= until => {
                    let Some(Places { slot, .. }) = self.places else {
                        break;
                    };
                    self.hover(slot, ON_SLOT + self.finding, Then::Find, now);
                }
                Step::Hover { at, until, then } if now >= until => self.hovered(at, then, now),
                Step::Aimed { at, until, click } if now >= until => {
                    self.core.push(Action::MoveMouse(at.center()));
                    self.core.press(LEFT);
                    let until = after(now, CLICK);
                    self.step = Step::Clicked { at, until, click };
                }
                Step::Clicked { at, until, click } if now >= until => {
                    self.core.release(LEFT);
                    self.clicked(at, click, now);
                }
                Step::Closing { until } if now >= until => {
                    self.core.release(self.config.inventory);
                    let until = after(now, CLOSING);
                    self.step = Step::Closed { until };
                }
                Step::Closed { until } if now >= until => {
                    self.core.press_if_up(RIGHT);
                    let until = after(now, self.config.aim());
                    self.step = Step::Aiming { until };
                }
                Step::Aiming { until } if now >= until => {
                    self.let_go(now);
                    self.core.press_if_up(LEFT);
                    self.shots += 1;
                    self.core.say(format!("75 Damage: shot {}", self.shots));
                    let until = after(now, SHOT);
                    self.step = Step::Shooting { until };
                }
                Step::Shooting { until } if now >= until => {
                    self.core.release(LEFT);
                    let until = after(now, AFTER_SHOT);
                    self.step = Step::Shot { until };
                }
                Step::Shot { until } if now >= until => {
                    self.core.release(RIGHT);
                    self.open(true, now);
                }
                _ => break,
            }
        }
        self.too_long(now);
        if let Step::Hover { at, .. } = self.step {
            if self.next.is_some_and(|next| now >= next) {
                self.core.push(Action::MoveMouse(at.center()));
                self.next = Some(after(now, HOVER));
            }
        }
        self.ask(now);
        self.core.take()
    }
}

impl Macro for Damage75 {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.begin(now);
            if self.step == Step::KeyUp {
                self.open(true, now);
            }
        }
        self.run(now)
    }

    fn cancel(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "75 Damage stopped.", now);
        } else {
            self.release_key();
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            let text = "75 Damage stopped: Destiny lost focus.";
            self.finish(EndReason::FocusLost, text, now);
        } else if *event == Event::Focus(false) {
            self.release_key();
        }
        let (id, covered) = self.look.unwrap_or_default();
        match event {
            Event::Image { id: of, image } if *of == id => self.search(image, covered),
            Event::ImageFailed { id: of } if *of == id => self.seen(None, now),
            Event::GunsSeen { id: of, seen } if *of == id => self.seen(Some(*seen), now),
            _ => {}
        }
        self.run(now)
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        let next = self.next.filter(|_| self.look.is_none());
        let (step, next) = match self.step {
            Step::Idle | Step::KeyUp => (None, None),
            Step::Opening { until }
            | Step::Opened { until }
            | Step::Aimed { until, .. }
            | Step::Clicked { until, .. }
            | Step::Closing { until }
            | Step::Closed { until }
            | Step::Aiming { until }
            | Step::Shooting { until }
            | Step::Shot { until } => (Some(until), None),
            Step::Hover { until, .. } => (Some(until), self.next),
            Step::Slot { .. } | Step::Guns { .. } | Step::Leaving { .. } => (self.limit(), next),
        };
        [
            step,
            next,
            self.release_7500,
            self.release_3074,
            self.key_up,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
