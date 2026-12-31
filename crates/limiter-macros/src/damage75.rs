//! 75 Damage: swaps between Duality and Lorentz Driver with 7500 held, and
//! shoots just before 7500 lets go.
//!
//! One round: open the inventory, see that Duality is equipped, find Lorentz Driver
//! and rest the mouse on it, tick 7500, click, close the inventory, aim,
//! shoot, untick 7500. The shorter 7500 is held, the more reliably the shot counts, so
//! every look at the screen comes before the tick, and so does the wait for the user to
//! let go of the left button before the click. The game only hears of the swap after the
//! shot, so whether Lorentz Driver was really equipped shows when the inventory opens
//! again. A round only counts if it was. After any step that did not work, the ports are
//! released and everything starts again from Duality.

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
/// Neither gun in the slot for this long: another one may be equipped, and Duality
/// beside it. And how long to look for it there before the key is pressed again.
const OTHER_GUN: Duration = ms(900);
const OTHER_GUN_LOOK: Duration = ms(1000);
/// How long to wait for the user to let go of the left button before a click or a
/// shot.
const LEFT_WAIT: Duration = ms(2000);
/// This many failures in a row end it.
const FAILURES: u32 = 5;
/// After a shot Lorentz Driver should be in the slot. How long it can still be
/// Duality before the swap has failed.
const DOUBT: Duration = ms(1000);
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
/// Before the button goes down on a gun, and from the tick of 7500 to the click on
/// Lorentz Driver: the click must not get out before 7500 is held.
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
    /// [`MAX_UNTICK_AFTER`]. The shot comes 50 ms before that. Both come later if the
    /// user holds the left button.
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
    /// On Lorentz Driver. 7500 is ticked just before it.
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
    /// The mouse is about to press. With 7500 ticked if it is for Lorentz Driver.
    Aimed {
        at: Area,
        until: Instant,
        click: Click,
    },
    /// The user holds the left button, so a click would do nothing. 7500 is not ticked.
    Waiting {
        at: Area,
        /// When the click was due.
        since: Instant,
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
    /// The user holds the left button, so the game would not see the shot.
    Blocked {
        since: Instant,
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
    /// try. Then only those are looked for.
    icons: Arc<[Vec<GunIcon>; 2]>,
    looks: [Option<usize>; 2],
    step: Step,
    started: Option<Instant>,
    shots: u32,
    /// After an opening press and whenever a gun shows. Not after a second press
    /// for the same opening: that may just as well have closed it.
    inventory_open: bool,
    /// Whether the inventory key was pressed a second time for this opening.
    pressed_again: bool,
    /// Where the slot is in the last picture.
    slot: Option<Area>,
    /// The equipped gun, if it is one of the two, and where it is.
    equipped: Option<(Option<Gun>, Area)>,
    /// There was a shot, so Lorentz Driver has to be in the slot now.
    expected: bool,
    /// Since when the slot shows Duality although it should not.
    doubt: Option<Instant>,
    /// Tries in a row that did not work.
    failures: u32,
    /// Whether the user holds the left button.
    left_down: bool,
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
    /// Duality was no longer in its place at the last look.
    gone: bool,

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
            pressed_again: false,
            slot: None,
            equipped: None,
            expected: false,
            doubt: None,
            failures: 0,
            left_down: false,
            scores: [0, 0],
            look: None,
            next: None,
            blind: false,
            unsure: None,
            beside: None,
            clicked_at: None,
            clicked_again: false,
            gone: false,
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
                self.open(false, now);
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
            self.failures = 0;
            self.forget();
            // The user may have ticked it. The checks come first.
            self.untick();
        }
    }

    /// Forgets what this try has found out.
    fn forget(&mut self) {
        self.looks = [None, None];
        self.equipped = None;
        self.expected = false;
        self.doubt = None;
        self.beside = None;
    }

    /// A step did not work: releases everything, and starts again from Duality, or
    /// gives up after too many times.
    fn fail(&mut self, what: &str, now: Instant) {
        self.failures += 1;
        if self.failures >= FAILURES {
            let text = format!(
                "75 Damage stopped after {FAILURES} failures in a row. The last one: {what}."
            );
            self.finish(EndReason::TimedOut, text, now);
            return;
        }
        for input in [LEFT, RIGHT, self.config.inventory] {
            self.core.release(input);
        }
        self.untick();
        self.free_3074();
        let number = self.failures + 1;
        self.core
            .say(format!("75 Damage: try {number} of {FAILURES}. {what}."));
        self.forget();
        if self.inventory_open {
            self.pressed_again = false;
            self.look_for(Step::Slot { since: now }, now);
        } else {
            self.open(false, now);
        }
    }

    fn finish(&mut self, reason: EndReason, text: impl Into<String>, now: Instant) {
        // Also if it was the user who ticked it. This sends what is held.
        self.core.set_module_for_good(HOLD_7500, false);
        self.core.end(reason, text);
        self.step = Step::Idle;
        self.started = None;
        self.look = None;
        // The app says it again at the next start.
        self.left_down = false;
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

    /// Presses the inventory key, perhaps for the second time.
    fn open(&mut self, again: bool, now: Instant) {
        self.core.press_if_up(self.config.inventory);
        self.inventory_open = !again;
        self.pressed_again = again;
        self.look = None;
        let until = after(now, KEY_HOLD);
        self.step = Step::Opening { until };
    }

    fn look_for(&mut self, step: Step, first: Instant) {
        self.step = step;
        self.look = None;
        self.blind = false;
        self.unsure = None;
        self.gone = false;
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
            Then::Find => self.look_for(Step::Guns { since: now }, now),
            Then::Click(click) => self.aim(at, click, now),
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

    /// The slot shows this gun, or another one.
    fn equipped(&mut self, gun: Option<Gun>, at: Area, now: Instant) {
        self.doubt = None;
        self.expected = false;
        self.equipped = Some((gun, at));
        // Also if the user has ticked it.
        self.untick();
        self.hover(at, ON_SLOT, Then::Find, now);
    }

    /// Duality has left its place, and Lorentz Driver is there now.
    fn duality_equipped(&mut self, at: Area, now: Instant) {
        self.look = None;
        self.hover(at, ON_GUN, Then::Click(Click::Lorentz), now);
    }

    /// Gets ready to press the button, once the user does not hold it. This is the
    /// only place that ticks 7500.
    fn aim(&mut self, at: Area, click: Click, now: Instant) {
        self.core.push(Action::MoveMouse(at.center()));
        let until = after(now, BEFORE_CLICK);
        if self.left_down {
            self.wait(at, click, until, now);
            return;
        }
        if click == Click::Lorentz {
            self.tick();
        }
        self.step = Step::Aimed { at, until, click };
    }

    /// Waits for the user to let go of the left button, without 7500. The click was
    /// due at `due`.
    fn wait(&mut self, at: Area, click: Click, due: Instant, now: Instant) {
        self.untick();
        self.next = Some(after(now, HOVER));
        self.step = Step::Waiting {
            at,
            since: due,
            click,
        };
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
        self.slot = ImageArea::EnergyIcon.area(image.game());
        let beside = self.beside.map(|found| found.at);
        let (part, only, near, only_near) = match self.step {
            Step::Slot { .. } => {
                let near = self.equipped.map(|(_, slot)| slot);
                (ImageArea::EnergySlot, None, near, false)
            }
            Step::Guns { .. } => (ImageArea::EnergyGuns, Some(self.wanted()), beside, false),
            Step::Leaving { at, .. } => (ImageArea::EnergyGuns, None, Some(at), true),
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

    /// The gun to look for beside the slot.
    fn wanted(&self) -> Gun {
        match self.equipped {
            Some((Some(Gun::Duality), _)) => Gun::Lorentz,
            _ => Gun::Duality,
        }
    }

    /// Takes the result of a look. `None` if the screen could not be read.
    fn seen(&mut self, seen: Option<GunsSeen>, now: Instant) {
        self.look = None;
        self.blind = seen.is_none();
        let before = self.unsure.take();
        let Some(seen) = seen else { return };
        let both = [seen.duality, seen.lorentz];
        for (best, gun) in self.scores.iter_mut().zip(both) {
            *best = gun.score.max(*best);
        }
        let find = |gun: Gun| {
            let covered = seen.covered;
            let GunSeen { area, look, .. } = both[gun as usize];
            area.map(|at| Found {
                gun,
                at,
                look,
                covered,
            })
        };
        match self.step {
            Step::Slot { since } => {
                let best = if seen.duality.score >= seen.lorentz.score {
                    find(Gun::Duality).or(find(Gun::Lorentz))
                } else {
                    find(Gun::Lorentz).or(find(Gun::Duality))
                };
                match best {
                    Some(found) => self.in_the_slot(found, before, now),
                    None if !self.expected && now >= since + OTHER_GUN => {
                        // The guns beside it only show with the mouse on the slot.
                        if let Some(slot) = self.slot {
                            self.equipped(None, slot, now);
                        }
                    }
                    None => {}
                }
            }
            Step::Guns { .. } => {
                let Some((_, slot)) = self.equipped else {
                    return;
                };
                let beside = |found: &Found| !found.at.overlaps(slot);
                let Some(found) = find(self.wanted()).filter(beside) else {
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
                let there = |gun: Gun| find(gun).is_some_and(|found| found.at.overlaps(at));
                if there(Gun::Duality) {
                    self.gone = false;
                    if now >= since + CLICK_AGAIN && !self.clicked_again {
                        self.clicked_again = true;
                        self.hovered(at, Then::Click(Click::DualityAgain), now);
                    }
                } else if there(Gun::Lorentz) {
                    // They have changed places.
                    self.duality_equipped(at, now);
                } else if std::mem::replace(&mut self.gone, true) {
                    // Another gun was equipped, or something is in the way. The slot
                    // has to show it.
                    self.look_for(Step::Slot { since: now }, now);
                }
            }
            _ => {}
        }
    }

    /// One of the two guns is in the slot.
    fn in_the_slot(&mut self, found: Found, before: Option<Found>, now: Instant) {
        self.inventory_open = true;
        if found.covered && !before.is_some_and(|before| found.confirms(before)) {
            self.unsure = Some(found);
            return;
        }
        if self.expected {
            if found.gun == Gun::Duality {
                let since = *self.doubt.get_or_insert(now);
                self.unsure = Some(found);
                if now >= since + DOUBT {
                    let what = "Lorentz Driver was not equipped, Duality still was after the shot";
                    self.fail(what, now);
                }
                return;
            }
            // The last round has worked.
            self.failures = 0;
        }
        self.remember(found);
        self.equipped(Some(found.gun), found.at, now);
    }

    /// Only looks for this look of the gun from now on.
    fn remember(&mut self, found: Found) {
        if !found.covered {
            self.looks[found.gun as usize] = Some(found.look);
        }
    }

    /// The best similarity of this gun in this step, or of both.
    fn best(&self, only: Option<Gun>) -> String {
        let [duality, lorentz] = self.scores;
        let (name, score) = match only {
            Some(Gun::Duality) => ("Duality", duality),
            Some(Gun::Lorentz) => ("Lorentz Driver", lorentz),
            None if duality >= lorentz => ("Duality", duality),
            None => ("Lorentz Driver", lorentz),
        };
        #[allow(clippy::cast_possible_truncation)]
        let needed = (WHOLE_MIN * 100.0).round() as i32;
        let score = score.max(0) / 10;
        format!("best match {name} with {score} %, {needed} % needed")
    }

    /// Gives up on a step that takes too long.
    fn too_long(&mut self, now: Instant) {
        let what = match self.step {
            Step::Slot { since } if now >= since + PRESS_AGAIN && !self.pressed_again => {
                self.open(true, now);
                return;
            }
            Step::Slot { since } if now >= since + GIVE_UP => format!(
                "no Duality or Lorentz Driver in the energy slot, or the inventory did not \
                 open ({})",
                self.best(None)
            ),
            Step::Guns { since } => {
                let known = self.equipped.is_some_and(|(gun, _)| gun.is_some());
                if now < since + if known { GIVE_UP } else { OTHER_GUN_LOOK } {
                    return;
                }
                if !known && !self.pressed_again {
                    // Perhaps it is not open at all.
                    self.open(true, now);
                    return;
                }
                let wanted = self.wanted();
                let best = self.best(Some(wanted));
                match (known, wanted) {
                    (true, Gun::Lorentz) => {
                        format!("Lorentz Driver not found in the inventory ({best})")
                    }
                    (true, Gun::Duality) => format!("Duality not found in the inventory ({best})"),
                    (false, _) => format!(
                        "neither gun in the energy slot and Duality not found beside it, or \
                         the inventory did not open ({best})"
                    ),
                }
            }
            Step::Leaving { since, .. } if now >= since + GIVE_UP => {
                "Duality was not equipped by the click on it".to_owned()
            }
            Step::Waiting { since, .. } if now >= since + LEFT_WAIT => {
                "the left mouse button was held, so the click on the gun was not possible"
                    .to_owned()
            }
            Step::Blocked { since } if now >= since + LEFT_WAIT => {
                "the left mouse button was held, so the shot was not possible".to_owned()
            }
            _ => return,
        };
        let looking = !matches!(self.step, Step::Waiting { .. } | Step::Blocked { .. });
        if self.blind && looking {
            self.fail("the screen could not be read", now);
        } else {
            self.fail(&what, now);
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
                Step::Opening { until } if now >= until => {
                    self.core.release(self.config.inventory);
                    self.look_for(Step::Slot { since: now }, now);
                }
                Step::Hover { at, until, then } if now >= until => self.hovered(at, then, now),
                Step::Aimed { at, until, click } if self.left_down => {
                    self.wait(at, click, until, now);
                }
                Step::Aimed { at, until, click } if now >= until => {
                    self.core.push(Action::MoveMouse(at.center()));
                    self.core.press(LEFT);
                    let until = after(now, CLICK);
                    self.step = Step::Clicked { at, until, click };
                }
                // The game needs a moment to notice.
                Step::Waiting { at, click, .. } if !self.left_down => self.aim(at, click, now),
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
                Step::Aiming { until } if now >= until && self.left_down => {
                    self.step = Step::Blocked { since: now };
                }
                Step::Blocked { .. } if !self.left_down => {
                    let until = after(now, BEFORE_CLICK);
                    self.step = Step::Aiming { until };
                }
                Step::Aiming { until } if now >= until => {
                    self.let_go(now);
                    self.core.press_if_up(LEFT);
                    self.shots += 1;
                    self.expected = true;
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
                    self.open(false, now);
                }
                _ => break,
            }
        }
        self.too_long(now);
        if let Step::Hover { at, .. } | Step::Waiting { at, .. } = self.step {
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
                self.open(false, now);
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
            Event::Input { input, down, .. } if *input == LEFT => self.left_down = *down,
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
            | Step::Aimed { until, .. }
            | Step::Clicked { until, .. }
            | Step::Closing { until }
            | Step::Closed { until }
            | Step::Aiming { until }
            | Step::Shooting { until }
            | Step::Shot { until } => (Some(until), None),
            Step::Hover { until, .. } => (Some(until), self.next),
            Step::Waiting { since, .. } => (Some(since + LEFT_WAIT), self.next),
            Step::Blocked { since } => (Some(since + LEFT_WAIT), None),
            Step::Slot { since } if !self.pressed_again => (Some(since + PRESS_AGAIN), next),
            Step::Guns { since } if self.equipped.is_none_or(|(gun, _)| gun.is_none()) => {
                (Some(since + OTHER_GUN_LOOK), next)
            }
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
