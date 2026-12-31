//! Finds the loadout slots on the screen, so that nobody has to click them in.
//!
//! Every swap does that by itself. [`SlotFinder`] does only that, as a test for the
//! user.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::image::Area;
use crate::opening::{Opened, Opening};
use crate::slots::default_slot_points;
use crate::swaps::{MenuTiming, SLOT_COUNT};
use crate::types::{after, Action, EndReason, Event, Input, Macro, Point, Status};

const ESCAPE: Input = Input::Key(0x1B);

const FOCUS_LIMIT: Duration = Duration::from_secs(4);
/// For the game to draw again after it came to the front.
const FOCUS_SETTLE: Duration = Duration::from_millis(500);
/// More patient than a swap.
const INVENTORY_LIMIT: Duration = Duration::from_secs(2);
const INVENTORY_SETTLE: Duration = Duration::from_millis(300);
const PAGE_LIMIT: Duration = Duration::from_secs(5);

/// Positions of the loadout slots that a swap or [`SlotFinder`] found. One set is
/// enough for all profiles.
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
}

impl FoundSlots {
    /// Goes up when saved positions are no longer good enough.
    pub const VERSION: u32 = 1;

    pub(crate) fn new(slots: &[Point], game: Area) -> Self {
        let inside = |point: &Point| Point {
            x: point.x.saturating_sub(game.x),
            y: point.y.saturating_sub(game.y),
        };
        Self {
            version: Self::VERSION,
            width: game.width,
            height: game.height,
            points: slots.iter().map(inside).collect(),
        }
    }

    /// Whether they can be used in this game window. It may have moved.
    pub fn fits(&self, game: Area) -> bool {
        self.version == Self::VERSION
            && (self.width, self.height) == (game.width, game.height)
            && (1..=SLOT_COUNT).contains(&self.points.len())
    }
}

pub(crate) fn on_screen(point: Point, game: Area) -> Point {
    Point {
        x: point.x.saturating_add(game.x),
        y: point.y.saturating_add(game.y),
    }
}

/// Where the slots 1 to 20 probably are, to show them. A swap does not need this: it
/// finds the slots itself, see [`SwapProfile::found`](crate::SwapProfile::found).
///
/// First the points the user captured, then the found ones, then the defaults for the
/// size of the window. If there are found ones that fit, the defaults are not used at
/// all: a slot that was not found is not there. `captured` and the result are screen
/// positions. `game` is the game window, or `None` if there is none.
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

#[derive(Debug)]
enum Step {
    Idle,
    /// Waiting for Destiny to come to the front.
    Focus {
        until: Instant,
    },
    FocusSettle {
        until: Instant,
    },
    Opening(Box<Opening>),
    /// Closing the inventory again.
    CloseDown {
        until: Instant,
    },
}

/// Opens the loadout page, finds all slots and closes it again: a test of what
/// every swap does. It does not touch the mouse. See [`SlotFinder::take_found`].
#[derive(Debug)]
pub struct SlotFinder {
    core: Core,
    menu: MenuTiming,
    step: Step,
    /// What came of it, until the inventory is closed.
    result: Option<Result<FoundSlots, String>>,
    columns: usize,
    failure: Option<String>,
    found: Option<FoundSlots>,
}

impl SlotFinder {
    /// Creates an idle finder. From `menu` it uses the two keys, how long they are
    /// held, and nothing else.
    pub fn new(menu: MenuTiming) -> Self {
        Self {
            core: Core::new(),
            menu,
            step: Step::Idle,
            result: None,
            columns: 0,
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

    fn finish(&mut self, reason: EndReason, text: impl Into<String>) {
        // The pictures in it are large.
        self.step = Step::Idle;
        self.result = None;
        self.core.end(reason, text);
    }

    /// Ends it early. No key can be pressed any more, so an inventory that is open
    /// stays open.
    fn stop(&mut self, reason: EndReason, text: &str) {
        match self.step {
            // It is known by now, and the key was pressed.
            Step::CloseDown { .. } => self.end(),
            Step::Opening(_) => {
                self.finish(reason, format!("{text} The inventory may still be open."));
            }
            _ => self.finish(reason, text),
        }
    }

    fn fail(&mut self, problem: String) {
        self.finish(EndReason::TimedOut, problem.clone());
        self.failure = Some(problem);
    }

    fn end(&mut self) {
        match self.result.take() {
            Some(Ok(found)) => {
                let text = format!(
                    "Found {} loadout slots in {} columns.",
                    found.points.len(),
                    self.columns
                );
                self.found = Some(found);
                self.finish(EndReason::Completed, text);
            }
            Some(Err(problem)) => self.fail(problem),
            None => self.fail("Finding the slots failed.".into()),
        }
    }

    fn open(&mut self, now: Instant) {
        let menu = MenuTiming {
            inventory_watch: Some(INVENTORY_LIMIT),
            inventory_settle: INVENTORY_SETTLE,
            loadout_settle: Duration::ZERO,
            ..self.menu
        };
        self.core.say("Opening the loadout page");
        let mut opening = Opening::begin(&mut self.core, menu, None, Vec::new(), now);
        opening.page_limit = PAGE_LIMIT;
        self.step = Step::Opening(Box::new(opening));
    }

    fn opened(&mut self, result: Opened, game: Option<Area>, now: Instant) {
        let (result, close) = match (result, game) {
            (
                Opened::Yes {
                    grid: Some(grid), ..
                },
                Some(game),
            ) => {
                self.columns = grid.columns;
                (Ok(FoundSlots::new(&grid.slots, game)), true)
            }
            // Not without captured points, and the game is known from the picture.
            (Opened::Yes { .. }, _) => (Err("No loadout slots were seen.".into()), true),
            (Opened::No { problem, close }, _) => (
                Err(format!(
                    "Finding the slots failed. {problem} Check the inventory key and the \
                     loadout key, or capture the loadouts by hand."
                )),
                close,
            ),
        };
        self.result = Some(result);
        if close {
            self.core.press(self.menu.inventory_key);
            self.step = Step::CloseDown {
                until: after(now, self.menu.hold()),
            };
        } else {
            self.end();
        }
    }

    fn advance(&mut self, now: Instant) -> bool {
        match &mut self.step {
            Step::Focus { until } if now >= *until => self.fail(
                "Bringing Destiny to the front failed. Is it running? Click into its window and \
                 try again."
                    .into(),
            ),
            Step::FocusSettle { until } if now >= *until => self.open(now),
            Step::Opening(opening) => match opening.advance(&mut self.core, now) {
                Ok(more) => return more,
                Err(result) => {
                    let game = opening.game();
                    self.opened(result, game, now);
                }
            },
            Step::CloseDown { until } if now >= *until => {
                self.core.release(self.menu.inventory_key);
                self.end();
            }
            _ => return false,
        }
        true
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
        self.failure = None;
        self.found = None;
        self.core.begin("Looking for the loadout slots");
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
            self.stop(EndReason::Cancelled, "Search cancelled.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.stop(EndReason::FocusLost, "Search stopped: Destiny lost focus.");
            return self.core.take();
        }
        if !self.core.running() {
            return self.core.take();
        }
        match (event, &mut self.step) {
            (Event::Focus(true), Step::Focus { .. }) => {
                self.step = Step::FocusSettle {
                    until: after(now, FOCUS_SETTLE),
                };
            }
            (
                Event::Input {
                    input: ESCAPE,
                    down: true,
                    ..
                },
                Step::CloseDown { .. },
            ) => self.end(),
            // Destiny closes the page on Escape as well.
            (
                Event::Input {
                    input: ESCAPE,
                    down: true,
                    ..
                },
                _,
            ) => self.finish(EndReason::Cancelled, "Search cancelled."),
            (_, Step::Opening(opening)) => {
                if let Err(result) = opening.see(&mut self.core, event, now) {
                    let game = opening.game();
                    self.opened(result, game, now);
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
        match &self.step {
            Step::Idle => None,
            Step::Focus { until } | Step::FocusSettle { until } | Step::CloseDown { until } => {
                Some(*until)
            }
            Step::Opening(opening) => opening.next_deadline(),
        }
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
