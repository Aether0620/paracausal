//! 75 Damage: swaps between Duality and Lorentz Driver with 7500 held, and
//! shoots just before 7500 lets go.
//!
//! One round: open the inventory, equip Duality, tick 7500 as soon as it is, click
//! Lorentz Driver, close the inventory, aim, shoot, untick 7500. The game only hears of
//! the swap after the shot. The first round ticks 7500 at the start.
//!
//! The steps, their order and their times are those of preview 3, which works in the
//! game. Later versions checked more and ticked later, and weapon models stopped
//! loading after a few rounds. Why is not known, so nothing here may be added to a
//! normal round; `tests/damage75.rs` has the whole list of actions.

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
/// No gun in the slot for this long: the key press may have been missed.
const PRESS_AGAIN: Duration = ms(1500);
/// After a shot Lorentz Driver should be in the slot. How long to doubt that it
/// is Duality.
const DOUBT: Duration = ms(1000);
/// This many shots in a row without a swap end it.
const FAILED_SWAPS: u32 = 3;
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
    /// Find the other gun beside the slot.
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
    /// The inventory key is down. `since` is when looking at the slot started, if
    /// it did.
    Opening {
        until: Instant,
        since: Option<Instant>,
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
    /// Looking for the gun that is not equipped.
    Guns {
        since: Instant,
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
    /// The equipped gun and where it is.
    equipped: Option<(Gun, Area)>,
    /// Since when the slot shows Duality although it should not.
    doubt: Option<Instant>,
    /// Shots in a row after which it still was Duality.
    failed_swaps: u32,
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
    /// Where a gun was last found beside the slot.
    beside: Option<Found>,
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
            equipped: None,
            doubt: None,
            failed_swaps: 0,
            scores: [0, 0],
            look: None,
            next: None,
            blind: false,
            unsure: None,
            beside: None,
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
                self.open(None, now);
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
            self.equipped = None;
            self.doubt = None;
            self.failed_swaps = 0;
            self.beside = None;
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

    /// Presses the inventory key. `since` is for a second try.
    fn open(&mut self, since: Option<Instant>, now: Instant) {
        self.core.press_if_up(self.config.inventory);
        self.inventory_open = since.is_none();
        self.look = None;
        let until = after(now, KEY_HOLD);
        self.step = Step::Opening { until, since };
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
                if self.equipped.is_some_and(|(gun, _)| gun == Gun::Duality) {
                    self.tick();
                }
                self.look_for(Step::Guns { since: now }, now);
            }
            Then::Click(click) => {
                self.core.push(Action::MoveMouse(at.center()));
                let until = after(now, BEFORE_CLICK);
                self.step = Step::Aimed { at, until, click };
            }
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
                self.hover(at, AFTER_CLICK, Then::Check, now);
            }
            Click::DualityAgain => {
                let since = self.clicked_at.unwrap_or(now);
                self.look_for(Step::Leaving { at, since }, after(now, LOOK_AGAIN));
            }
            Click::Lorentz => self.hover(at, ON_GUN, Then::Close, now),
        }
    }

    /// The slot shows this gun.
    fn equipped(&mut self, gun: Gun, at: Area, now: Instant) {
        self.doubt = None;
        self.inventory_open = true;
        self.equipped = Some((gun, at));
        if gun == Gun::Lorentz {
            self.untick();
        }
        self.hover(at, ON_SLOT, Then::Find, now);
    }

    /// Duality has left its place, and Lorentz Driver is there now.
    fn duality_equipped(&mut self, at: Area, now: Instant) {
        self.look = None;
        self.tick();
        self.hover(at, ON_GUN, Then::Click(Click::Lorentz), now);
    }

    // ---- Looking ----

    /// Asks for a picture, if it is time for one and none is on its way.
    fn ask(&mut self, now: Instant) {
        if self.look.is_some() || self.next.is_none_or(|next| now < next) {
            return;
        }
        let (area, covered, pause) = match self.step {
            Step::Slot { since } => (ImageArea::EnergySlot, now >= since + COVERED_SLOT, LOOK),
            Step::Guns { since } => {
                // This keeps the other guns on the screen.
                if let Some((_, slot)) = self.equipped {
                    self.core.push(Action::MoveMouse(slot.center()));
                }
                (ImageArea::EnergyGuns, now >= since + COVERED_GUNS, LOOK)
            }
            Step::Leaving { .. } => {
                let covered = self.beside.is_some_and(|found| found.covered);
                (ImageArea::EnergyGuns, covered, LOOK_AGAIN)
            }
            _ => return,
        };
        self.look = Some((self.core.request_image(area), covered));
        self.next = Some(after(now, pause));
    }

    fn search(&mut self, image: &Arc<ScreenImage>, covered: bool) {
        let beside = self.beside.map(|found| found.at);
        let (part, only, near, only_near) = match self.step {
            Step::Slot { .. } => {
                let near = self.equipped.map(|(_, slot)| slot);
                (ImageArea::EnergySlot, None, near, false)
            }
            Step::Guns { .. } => {
                let wanted = self.equipped.map(|(gun, _)| gun.other());
                (ImageArea::EnergyGuns, wanted, beside, false)
            }
            Step::Leaving { at, .. } => (ImageArea::EnergyGuns, Some(Gun::Duality), Some(at), true),
            _ => return,
        };
        let id = self.core.search_image(GunSearch {
            image: Arc::clone(image),
            part,
            icons: Arc::clone(&self.icons),
            looks: self.looks,
            only,
            near,
            only_near,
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
            let all = guns.into_iter().filter_map(found);
            all.max_by_key(|(score, _)| *score).map(|(_, found)| found)
        });
        let before = self.unsure.take();
        match self.step {
            Step::Slot { .. } => {
                let Some(found) = best else { return };
                if found.covered && !before.is_some_and(|before| found.confirms(before)) {
                    self.unsure = Some(found);
                    return;
                }
                if self.shots > 0 && found.gun == Gun::Duality {
                    let since = *self.doubt.get_or_insert(now);
                    if now < since + DOUBT {
                        self.unsure = Some(found);
                        return;
                    }
                    self.failed_swaps += 1;
                    if self.failed_swaps >= FAILED_SWAPS {
                        // A gun shows, so it is open. This closes it.
                        self.inventory_open = true;
                        let text = format!(
                            "75 Damage stopped: Lorentz Driver was not equipped after \
                             {FAILED_SWAPS} shots in a row. Check that it is beside Duality in \
                             the energy slot and keep your hands off the mouse."
                        );
                        self.finish(EndReason::TimedOut, text, now);
                        return;
                    }
                    self.core.say(
                        "75 Damage: the last shot did not count, Lorentz Driver was not \
                         equipped. Trying again.",
                    );
                } else {
                    self.failed_swaps = 0;
                }
                self.remember(found);
                self.equipped(found.gun, found.at, now);
            }
            Step::Guns { .. } => {
                let Some((gun, slot)) = self.equipped else {
                    return;
                };
                let beside = |found: &Found| found.gun == gun.other() && !found.at.overlaps(slot);
                let Some(found) = best.filter(beside) else {
                    return;
                };
                if !before.is_some_and(|before| found.confirms(before)) {
                    self.unsure = Some(found);
                    return;
                }
                self.remember(found);
                self.beside = Some(found);
                self.clicked_again = false;
                let click = match found.gun {
                    Gun::Duality => Click::Duality,
                    Gun::Lorentz => Click::Lorentz,
                };
                self.hover(found.at, ON_GUN, Then::Click(click), now);
            }
            Step::Leaving { at, since } => {
                // Not knowing is not the same as gone.
                let there = best.is_some_and(|found| found.gun == Gun::Duality);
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

    /// Gives up on a look that takes too long.
    fn too_long(&mut self, now: Instant) {
        let (since, missing) = match (self.step, self.equipped) {
            (Step::Slot { since }, _) => (since, None),
            (Step::Guns { since }, Some((gun, _))) => (since, Some(gun.other())),
            (Step::Leaving { at, since }, _) => {
                if now >= since + GIVE_UP {
                    // Perhaps it only looks as if it is still there.
                    self.core.say(
                        "75 Damage: Duality may not be equipped, the click on it did not \
                         show. Going on.",
                    );
                    self.duality_equipped(at, now);
                }
                return;
            }
            _ => return,
        };
        if now >= since + GIVE_UP {
            let what = match missing {
                _ if self.blind => "the screen could not be read. Make sure that Destiny is \
                                    visible, then start it again"
                    .to_owned(),
                None => {
                    let [duality, lorentz] = self.scores;
                    let gun = if duality >= lorentz {
                        Gun::Duality
                    } else {
                        Gun::Lorentz
                    };
                    format!(
                        "no Duality or Lorentz Driver in the energy slot, or the inventory did \
                         not open ({}). Equip Duality or Lorentz Driver first, and check the \
                         inventory key",
                        self.best(gun)
                    )
                }
                Some(gun) => format!(
                    "{name} not found in the inventory ({}). Put {name} on this character, or \
                     take a picture of it under Modules > 75 Damage",
                    self.best(gun),
                    name = gun.name()
                ),
            };
            let text = format!("75 Damage stopped: {what}.");
            self.finish(EndReason::TimedOut, text, now);
        } else if matches!(self.step, Step::Slot { .. })
            && self.inventory_open
            && now >= since + PRESS_AGAIN
        {
            self.open(Some(since), now);
        }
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
                Step::Opening { until, since } if now >= until => {
                    self.core.release(self.config.inventory);
                    let since = since.unwrap_or(now);
                    self.look_for(Step::Slot { since }, now);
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
                    self.open(None, now);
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
                self.open(None, now);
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
            Step::Opening { until, .. }
            | Step::Aimed { until, .. }
            | Step::Clicked { until, .. }
            | Step::Closing { until }
            | Step::Closed { until }
            | Step::Aiming { until }
            | Step::Shooting { until }
            | Step::Shot { until } => (Some(until), None),
            Step::Hover { until, .. } => (Some(until), self.next),
            Step::Slot { since } if self.inventory_open => (Some(since + PRESS_AGAIN), next),
            Step::Slot { since } | Step::Guns { since } | Step::Leaving { since, .. } => {
                (Some(since + GIVE_UP), next)
            }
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
