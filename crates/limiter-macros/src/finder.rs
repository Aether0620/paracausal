//! Finds the loadout slots on the screen, so that nobody has to click them in.
//!
//! Opens the loadout page as a swap does, looks for the slots in pictures from
//! before and after, and then checks each one by moving the mouse onto it. It
//! never clicks.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::grid::{Grid, Lit, Seen, Work};
use crate::image::{Area, ImageArea, ScreenImage};
use crate::slots::default_slot_points;
use crate::swaps::{MenuTiming, SLOT_COUNT};
use crate::types::{after, Action, EndReason, Event, Input, Macro, Point, SampleArea, Status};

const ESCAPE: Input = Input::Key(0x1B);

const FOCUS_LIMIT: Duration = Duration::from_secs(4);
/// For the game to draw again after it came to the front.
const FOCUS_SETTLE: Duration = Duration::from_millis(500);
const INVENTORY_CHECK: Duration = Duration::from_millis(20);
const INVENTORY_LIMIT: Duration = Duration::from_secs(2);
const INVENTORY_POINTS: u32 = 5;
const INVENTORY_SETTLE: Duration = Duration::from_millis(300);
/// After the loadout keys, for the page to slide in.
const PAGE_SETTLE: Duration = Duration::from_millis(500);
/// Between two pictures of the page, how many are taken before the loadout keys
/// are pressed again, and how often that is done.
const LOOK_GAP: Duration = Duration::from_millis(150);
const LOOKS: u32 = 6;
const ROUNDS: u32 = 3;
/// How long the mouse is on a slot before the picture, per try.
const HOVER_WAITS: [Duration; 3] = [
    Duration::from_millis(180),
    Duration::from_millis(300),
    Duration::from_millis(500),
];
/// After this many slots that did not react, each gets only one try.
const PATIENCE: usize = 5;
/// Share of the slots that must react, in percent. Unused and locked ones may
/// not.
const REACT_PERCENT: usize = 60;
/// How often a step may be repeated because the user moved the mouse.
const MAX_DISTURBED: u32 = 15;
/// A picture, or a search in one, takes no longer.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);
const TOTAL_LIMIT: Duration = Duration::from_secs(90);

/// Positions that [`SlotFinder`] found. One set is enough for all profiles.
///
/// All fields are plain numbers, to be saved as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundSlots {
    /// [`FoundSlots::VERSION`] when it was made.
    pub version: u32,
    /// Size of the game window. They are only right for exactly this one.
    pub width: i32,
    /// See `width`.
    pub height: i32,
    /// Slots 1, 2, 3 and so on, up to 20, from the top left corner of the game
    /// window.
    pub points: Vec<Point>,
    /// A pixel that is bright while the loadout page is open, also from the
    /// corner of the window. For [`MenuTiming::open_mark`].
    pub open_mark: Option<Point>,
}

impl FoundSlots {
    /// Goes up when saved positions are no longer good enough.
    pub const VERSION: u32 = 1;

    /// Whether they can be used in this game window. It may have moved.
    pub fn fits(&self, game: Area) -> bool {
        self.version == Self::VERSION
            && (self.width, self.height) == (game.width, game.height)
            && (1..=SLOT_COUNT).contains(&self.points.len())
    }

    /// [`FoundSlots::open_mark`] on the screen, if they fit this window.
    pub fn open_mark_in(&self, game: Area) -> Option<Point> {
        let mark = self.open_mark.filter(|_| self.fits(game))?;
        Some(on_screen(mark, game))
    }
}

fn on_screen(point: Point, game: Area) -> Point {
    Point {
        x: point.x.saturating_add(game.x),
        y: point.y.saturating_add(game.y),
    }
}

/// Where to click for slots 1 to 20. First the points the user captured, then
/// the found ones, then the defaults for the size of the window. If there are
/// found ones that fit, the defaults are not used at all: a slot that was not
/// found is not there. `captured` and the result are screen positions. `game` is
/// the game window, or `None` if there is none.
pub fn slot_points(
    captured: &[Option<Point>; SLOT_COUNT],
    found: Option<&FoundSlots>,
    game: Option<Area>,
) -> [Option<Point>; SLOT_COUNT] {
    let mut points = *captured;
    let Some(game) = game else {
        return points;
    };
    let others = match found.filter(|found| found.fits(game)) {
        Some(found) => found.points.clone(),
        None => default_slot_points(game.width, game.height)
            .map(Vec::from)
            .unwrap_or_default(),
    };
    for (point, other) in points.iter_mut().zip(others) {
        *point = point.or(Some(on_screen(other, game)));
    }
    points
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    /// Waiting for Destiny to come to the front.
    Focus {
        until: Instant,
    },
    FocusSettle {
        until: Instant,
    },
    /// The picture before anything is open.
    Before {
        id: u64,
        until: Instant,
    },
    InventoryDown {
        until: Instant,
    },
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
    /// Waiting for the next picture of the page.
    LookWait {
        until: Instant,
    },
    LookImage {
        id: u64,
        until: Instant,
    },
    LookSearch {
        id: u64,
        until: Instant,
    },
    /// The mouse is on a slot.
    HoverWait {
        until: Instant,
    },
    HoverImage {
        id: u64,
        until: Instant,
    },
    HoverSearch {
        id: u64,
        until: Instant,
    },
    /// Closing the inventory again.
    CloseDown {
        until: Instant,
    },
}

/// Finds all loadout slots by itself. See [`SlotFinder::take_found`].
#[derive(Debug)]
pub struct SlotFinder {
    core: Core,
    menu: MenuTiming,
    step: Step,
    until: Option<Instant>,
    game: Option<Area>,
    before: Option<Arc<ScreenImage>>,
    inventory_seen: bool,
    rounds: u32,
    looks: u32,
    /// The picture that is being searched.
    searched: Option<Arc<ScreenImage>>,
    /// The last picture of the page, and what was found in it.
    page: Option<Arc<ScreenImage>>,
    last: Option<Grid>,
    /// Two pictures without the mouse on a slot.
    calm: Option<[Arc<ScreenImage>; 2]>,
    grid: Option<Arc<Grid>>,
    slot: usize,
    tries: usize,
    reacted: Vec<bool>,
    /// The user moved the mouse during this step.
    disturbed: bool,
    disturbances: u32,
    /// What went wrong, until the inventory is closed.
    problem: Option<String>,
    failure: Option<String>,
    found: Option<FoundSlots>,
}

impl SlotFinder {
    /// Creates an idle finder. From `menu` it uses the two keys, how they are
    /// pressed, and nothing else.
    pub fn new(menu: MenuTiming) -> Self {
        Self {
            core: Core::new(),
            menu,
            step: Step::Idle,
            until: None,
            game: None,
            before: None,
            inventory_seen: false,
            rounds: 0,
            looks: 0,
            searched: None,
            page: None,
            last: None,
            calm: None,
            grid: None,
            slot: 0,
            tries: 0,
            reacted: Vec::new(),
            disturbed: false,
            disturbances: 0,
            problem: None,
            failure: None,
            found: None,
        }
    }

    /// Replaces the key settings. Returns false and changes nothing while
    /// running.
    pub fn set_menu(&mut self, menu: MenuTiming) -> bool {
        if self.core.running() {
            return false;
        }
        self.menu = menu;
        true
    }

    /// Removes and returns the result. There is one only after
    /// [`EndReason::Completed`], so otherwise keep what was saved before.
    pub fn take_found(&mut self) -> Option<FoundSlots> {
        self.found.take()
    }

    /// Why the last search found nothing, with the step that failed, as text for
    /// the user. `None` if it worked, was stopped by the user or is still
    /// running.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn finish(&mut self, reason: EndReason, text: String) {
        self.step = Step::Idle;
        self.until = None;
        // They are large.
        self.before = None;
        self.searched = None;
        self.page = None;
        self.calm = None;
        self.last = None;
        self.grid = None;
        self.core.end(reason, text);
    }

    /// Gives up at once.
    fn fail(&mut self, problem: String) {
        self.finish(EndReason::TimedOut, problem.clone());
        self.failure = Some(problem);
    }

    /// Closes the inventory, then ends.
    fn close(&mut self, problem: Option<String>, now: Instant) {
        self.problem = problem;
        self.core.press(self.menu.inventory_key);
        self.step = Step::CloseDown {
            until: after(now, self.menu.key_hold),
        };
    }

    fn give_up(&mut self, problem: impl Into<String>, now: Instant) {
        self.close(Some(problem.into()), now);
    }

    fn closed(&mut self) {
        if let Some(problem) = self.problem.take() {
            self.fail(problem);
            return;
        }
        let (Some(grid), Some(game)) = (self.grid.take(), self.game) else {
            return;
        };
        let inside = |point: Point| Point {
            x: point.x - game.x,
            y: point.y - game.y,
        };
        let count = grid.slots.len();
        let reacted = self.reacted.iter().filter(|reacted| **reacted).count();
        self.found = Some(FoundSlots {
            version: FoundSlots::VERSION,
            width: game.width,
            height: game.height,
            points: grid.slots.iter().copied().map(inside).collect(),
            open_mark: grid.mark.map(inside),
        });
        self.finish(
            EndReason::Completed,
            format!("Found {count} loadout slots. {reacted} of them reacted to the mouse."),
        );
    }

    /// Puts the mouse where it touches nothing.
    fn park(&mut self) {
        if let Some(game) = self.game {
            self.core.push(Action::MoveMouse(Point {
                x: game.x.saturating_add(10),
                y: game.y.saturating_add(game.height / 2),
            }));
        }
    }

    fn press_loadout_key(&mut self, left: u8, now: Instant) {
        self.step = if left > 0 {
            self.core.press(self.menu.loadout_key);
            Step::LoadoutDown {
                left: left - 1,
                until: after(now, self.menu.key_hold),
            }
        } else {
            self.park();
            self.looks = 0;
            self.look_after(PAGE_SETTLE, now)
        };
    }

    fn begin_round(&mut self, now: Instant) {
        self.rounds += 1;
        self.last = None;
        self.page = None;
        self.core.say("Opening the loadout page");
        self.press_loadout_key(self.menu.loadout_presses.max(1), now);
    }

    fn look_after(&mut self, wait: Duration, now: Instant) -> Step {
        self.disturbed = false;
        Step::LookWait {
            until: after(now, wait),
        }
    }

    /// Repeats a step that the user disturbed. Returns false if that happened
    /// too often.
    fn may_repeat(&mut self, now: Instant) -> bool {
        self.disturbances += 1;
        if self.disturbances > MAX_DISTURBED {
            self.give_up(
                "Checking the slots failed: the mouse was moved. Leave it alone during the \
                 search.",
                now,
            );
            return false;
        }
        true
    }

    fn see_page(&mut self, image: Arc<ScreenImage>, grid: Option<Grid>, now: Instant) {
        if self.disturbed {
            // The mouse may have been on a slot.
            if self.may_repeat(now) {
                self.last = None;
                self.park();
                self.step = self.look_after(LOOK_GAP, now);
            }
            return;
        }
        self.looks += 1;
        let before = self.page.replace(image.clone());
        if let (Some(last), Some(grid), Some(before)) = (&self.last, &grid, before) {
            if last.agrees(grid) {
                let mut grid = grid.clone();
                grid.mark = grid.mark.filter(|_| last.mark.is_some());
                self.reacted = vec![false; grid.slots.len()];
                self.grid = Some(Arc::new(grid));
                self.calm = Some([before, image]);
                self.slot = 0;
                self.tries = 0;
                self.hover(now);
                return;
            }
        }
        self.last = grid;
        if self.looks < LOOKS {
            self.step = self.look_after(LOOK_GAP, now);
        } else if self.rounds < ROUNDS {
            self.begin_round(now);
        } else if self.inventory_seen {
            self.give_up(
                "Finding the slots failed: no loadout slots were seen. Check that the loadout \
                 key opens the loadout page, or capture the slots by hand.",
                now,
            );
        } else {
            self.give_up(
                "Opening the inventory failed: it was not seen, and no loadout slots either. \
                 Check the inventory key.",
                now,
            );
        }
    }

    /// Puts the mouse on the current slot, or ends after the last one.
    fn hover(&mut self, now: Instant) {
        let Some(grid) = &self.grid else { return };
        let count = grid.slots.len();
        let Some(point) = grid.slots.get(self.slot).copied() else {
            self.judge(now);
            return;
        };
        self.core
            .say(format!("Checking slot {} of {count}", self.slot + 1));
        self.disturbed = false;
        self.core.push(Action::MoveMouse(point));
        let wait = HOVER_WAITS[self.tries.min(HOVER_WAITS.len() - 1)];
        self.step = Step::HoverWait {
            until: after(now, wait),
        };
    }

    fn see_hover(&mut self, lit: Lit, now: Instant) {
        if self.disturbed {
            if self.may_repeat(now) {
                self.hover(now);
            }
            return;
        }
        let dull = self.reacted[..self.slot].iter().filter(|r| !**r).count();
        self.tries += 1;
        let again = self.tries < HOVER_WAITS.len();
        match lit {
            Lit::Own => self.reacted[self.slot] = true,
            Lit::Other(_) if again => return self.hover(now),
            Lit::Other(other) => {
                self.give_up(
                    format!(
                        "Checking the slots failed: with the mouse on slot {}, slot {} lit up.",
                        self.slot + 1,
                        other + 1
                    ),
                    now,
                );
                return;
            }
            Lit::Nothing if again && dull < PATIENCE => return self.hover(now),
            Lit::Nothing => {}
        }
        self.slot += 1;
        self.tries = 0;
        self.hover(now);
    }

    /// Decides after all slots were checked.
    fn judge(&mut self, now: Instant) {
        let count = self.reacted.len();
        let reacted = self.reacted.iter().filter(|reacted| **reacted).count();
        let column = |first: usize| self.reacted.iter().skip(first).step_by(2).any(|r| *r);
        if reacted * 100 >= count * REACT_PERCENT && column(0) && column(1) {
            self.close(None, now);
        } else {
            self.give_up(
                format!(
                    "Checking the slots failed: only {reacted} of {count} lit up under the mouse."
                ),
                now,
            );
        }
    }

    fn see_image(&mut self, id: u64, image: &Arc<ScreenImage>, now: Instant) {
        let until = after(now, ANSWER_LIMIT);
        let game = *self.game.get_or_insert(image.game());
        let ours = match self.step {
            Step::Before { id, .. } | Step::LookImage { id, .. } | Step::HoverImage { id, .. } => {
                Some(id)
            }
            _ => None,
        };
        if ours != Some(id) {
            return;
        }
        if image.game() != game {
            self.give_up(
                "The search failed: Destiny's window was moved or resized during it.",
                now,
            );
            return;
        }
        if let Step::Before { .. } = self.step {
            self.before = Some(image.clone());
            self.core.say("Opening the inventory");
            self.core.press(self.menu.inventory_key);
            self.step = Step::InventoryDown {
                until: after(now, self.menu.key_hold),
            };
        } else if let Step::LookImage { .. } = self.step {
            let Some(before) = self.before.clone() else {
                return;
            };
            self.look_image(before, image.clone(), until);
        } else if let (Some(calm), Some(grid)) = (self.calm.clone(), self.grid.clone()) {
            let id = self.core.search_slots(Work::Hover {
                calm,
                now: image.clone(),
                grid,
                slot: self.slot,
            });
            self.step = Step::HoverSearch { id, until };
        }
    }

    fn look_image(&mut self, before: Arc<ScreenImage>, after: Arc<ScreenImage>, until: Instant) {
        self.searched = Some(after.clone());
        let id = self.core.search_slots(Work::Slots { before, after });
        self.step = Step::LookSearch { id, until };
    }

    fn advance(&mut self, now: Instant) -> bool {
        let menu = self.menu;
        if self.until.is_some_and(|until| now >= until) {
            // Closing is quick, so it need not end within the limit.
            self.until = None;
            if !matches!(self.step, Step::CloseDown { .. }) {
                self.out_of_time(now);
                return true;
            }
        }
        match self.step {
            Step::Focus { until } if now >= until => {
                self.fail(
                    "Bringing Destiny to the front failed. Is it running? Click into its window \
                     and try again."
                        .into(),
                );
            }
            Step::FocusSettle { until } if now >= until => {
                self.step = Step::Before {
                    id: self.core.request_image(ImageArea::Loadouts),
                    until: after(now, ANSWER_LIMIT),
                };
            }
            Step::InventoryDown { until } if now >= until => {
                self.core.release(menu.inventory_key);
                self.step = Step::InventoryWatch {
                    sample: None,
                    sample_at: now,
                    until: after(now, INVENTORY_LIMIT),
                };
            }
            // It may still be open: how it looks is only known for some screens.
            Step::InventoryWatch { until, .. } if now >= until => self.settle_inventory(now),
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
            }
            Step::InventorySettle { until } if now >= until => self.begin_round(now),
            Step::LoadoutDown { left, until } if now >= until => {
                self.core.release(menu.loadout_key);
                self.step = Step::LoadoutGap {
                    left,
                    until: after(now, menu.loadout_key_gap),
                };
            }
            Step::LoadoutGap { left, until } if now >= until => self.press_loadout_key(left, now),
            Step::LookWait { until } if now >= until => {
                self.core.say("Looking for the loadout slots");
                self.step = Step::LookImage {
                    id: self.core.request_image(ImageArea::Loadouts),
                    until: after(now, ANSWER_LIMIT),
                };
            }
            Step::HoverWait { until } if now >= until => {
                self.step = Step::HoverImage {
                    id: self.core.request_image(ImageArea::Loadouts),
                    until: after(now, ANSWER_LIMIT),
                };
            }
            Step::Before { until, .. } if now >= until => self.no_picture(now),
            Step::LookImage { until, .. }
            | Step::LookSearch { until, .. }
            | Step::HoverImage { until, .. }
            | Step::HoverSearch { until, .. }
                if now >= until =>
            {
                self.no_picture(now);
            }
            Step::CloseDown { until } if now >= until => {
                self.core.release(menu.inventory_key);
                self.closed();
            }
            _ => return false,
        }
        true
    }

    fn settle_inventory(&mut self, now: Instant) {
        self.step = Step::InventorySettle {
            until: after(now, INVENTORY_SETTLE),
        };
    }

    /// Whether the inventory key was pressed.
    fn opened(&self) -> bool {
        self.before.is_some()
    }

    fn no_picture(&mut self, now: Instant) {
        let problem = "Reading the screen failed: there was no picture of Destiny's window.";
        self.stop(problem, now);
    }

    fn out_of_time(&mut self, now: Instant) {
        self.stop("The search failed: it took too long.", now);
    }

    fn stop(&mut self, problem: &str, now: Instant) {
        if self.opened() {
            self.give_up(problem, now);
        } else {
            self.fail(problem.into());
        }
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        while self.advance(now) {}
        self.core.take()
    }
}

impl Macro for SlotFinder {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if self.core.running() {
            return Vec::new();
        }
        *self = Self {
            core: std::mem::replace(&mut self.core, Core::new()),
            ..Self::new(self.menu)
        };
        self.core.begin("Looking for the loadout slots");
        self.until = Some(after(now, TOTAL_LIMIT));
        self.step = if self.core.focused() == Some(true) {
            Step::FocusSettle { until: now }
        } else {
            self.core.push(Action::FocusGame);
            Step::Focus {
                until: after(now, FOCUS_LIMIT),
            }
        };
        self.run(now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Search cancelled.".into());
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "Search stopped: Destiny lost focus.".into(),
            );
            return self.core.take();
        }
        if !self.core.running() {
            return self.core.take();
        }
        match event {
            Event::Focus(true) if matches!(self.step, Step::Focus { .. }) => {
                self.step = Step::FocusSettle {
                    until: after(now, FOCUS_SETTLE),
                };
            }
            // Destiny closes the page on Escape as well.
            Event::Input {
                input: ESCAPE,
                down: true,
                ..
            } => self.finish(EndReason::Cancelled, "Search cancelled.".into()),
            Event::MouseMoved { dx, dy } if (*dx, *dy) != (0, 0) => self.disturbed = true,
            Event::BorderSample { id, white } if self.core.accept_sample(*id) => {
                if let Step::InventoryWatch { sample, .. } = &mut self.step {
                    if *sample == Some(*id) {
                        *sample = None;
                        if *white >= INVENTORY_POINTS {
                            self.inventory_seen = true;
                            self.settle_inventory(now);
                        }
                    }
                }
            }
            Event::Image { id, image } if self.core.accept_sample(*id) => {
                self.see_image(*id, image, now);
            }
            Event::ImageFailed { id } if self.core.accept_sample(*id) => self.no_picture(now),
            Event::SlotsSeen { id, seen } if self.core.accept_sample(*id) => {
                match (self.step, &seen.0) {
                    (Step::LookSearch { id: ours, .. }, Seen::Slots(grid)) if ours == *id => {
                        if let Some(image) = self.searched.take() {
                            self.see_page(image, grid.clone(), now);
                        }
                    }
                    (Step::HoverSearch { id: ours, .. }, Seen::Hover(lit)) if ours == *id => {
                        self.see_hover(*lit, now);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        self.run(now)
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        let next = match self.step {
            Step::Idle => return None,
            Step::InventoryWatch {
                sample: None,
                sample_at,
                until,
            } => until.min(sample_at),
            Step::Focus { until }
            | Step::FocusSettle { until }
            | Step::Before { until, .. }
            | Step::InventoryDown { until }
            | Step::InventoryWatch { until, .. }
            | Step::InventorySettle { until }
            | Step::LoadoutDown { until, .. }
            | Step::LoadoutGap { until, .. }
            | Step::LookWait { until }
            | Step::LookImage { until, .. }
            | Step::LookSearch { until, .. }
            | Step::HoverWait { until }
            | Step::HoverImage { until, .. }
            | Step::HoverSearch { until, .. }
            | Step::CloseDown { until } => until,
        };
        self.until.into_iter().chain([next]).min()
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
