//! Opens the loadout page and finds the slots on it. Used by [`SwapMacro`] and
//! [`SlotFinder`].
//!
//! The inventory key comes first. Once the inventory is seen, or after a short
//! wait, it presses the loadout key and looks for the page all the time. Another
//! press could close a page that is open, or one that the game is still opening. So
//! it only presses again if the page is not there after longer than a slow game
//! needs, and a picture from after that time shows no page. The page can still open
//! between that picture and the press. Then the next press opens it again: a swap has
//! time for three. The closed page can still show for a moment, so after a repeated
//! press only a picture from after a longer wait counts.
//!
//! [`SwapMacro`]: crate::SwapMacro
//! [`SlotFinder`]: crate::SlotFinder

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::finder::{on_screen, FoundSlots};
use crate::grid::{Grid, Page, Work};
use crate::image::{Area, ImageArea};
use crate::swaps::{MenuTiming, SLOT_COUNT};
use crate::types::{after, Event, Point, SampleArea};

/// Time between looks for the open inventory, and how many of the 10 points have to
/// match.
const INVENTORY_CHECK: Duration = Duration::from_millis(6);
const INVENTORY_POINTS: u32 = 5;
/// How long to look for it, unless [`MenuTiming::inventory_watch`] says otherwise.
/// Its points are only known for some screens, so this is not an error.
const INVENTORY_LIMIT: Duration = Duration::from_millis(600);
/// How long to look for it once more at the end. A slow game can have opened it
/// after the first look.
const INVENTORY_AGAIN: Duration = Duration::from_millis(150);
/// From one press of the loadout key to the next. A slow game can take a second to
/// open the page, and then it has to be found.
const PRESS_AGAIN: Duration = Duration::from_millis(1300);
/// The key is not pressed again if there is less time than this left for the page.
const LAST_PRESS: Duration = Duration::from_millis(1000);
/// How long to look for the page after the wait for the inventory. Enough for three
/// presses and a page that takes 1400 ms after the last one, if a picture and its
/// search take 60 ms each. Less than three times PRESS_AGAIN and LAST_PRESS, so there
/// is never a fourth press.
const PAGE_LIMIT: Duration = Duration::from_millis(4800);
/// Shortest wait after a repeated press, from when the key comes up. It may have
/// closed a page that had just opened, and that one must not be clicked while it still
/// shows.
const CLOSING: Duration = Duration::from_millis(400);
/// How much longer than the wait after a press it goes on if the page shows, for one
/// more picture and its search. Only matters if that wait ends after the limit.
const LAST_LOOK: Duration = Duration::from_millis(300);
/// Between two pictures, counted from the request, and after one that failed.
const LOOK_GAP: Duration = Duration::from_millis(15);
const FAILED_GAP: Duration = Duration::from_millis(100);
/// Slots that were not known before have to stay in the same place this long: the
/// page slides in.
const STEADY: Duration = Duration::from_millis(50);
/// Every one of so many looks tries all sizes. The first one is not among them.
const THOROUGH: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    InventoryDown {
        until: Instant,
    },
    /// Looking for the open inventory. One request at a time.
    InventoryWatch {
        sample: Option<u64>,
        sample_at: Instant,
        until: Instant,
    },
    /// Looking for the page.
    Page,
    /// The page did not open. Looking whether the inventory has to be closed.
    InventoryAgain {
        sample: u64,
        until: Instant,
    },
}

/// What a look for the page is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waiting {
    /// Until then.
    Pause(Instant),
    Image(u64),
    Search(u64),
}

#[derive(Debug, Clone)]
enum Seen {
    Known,
    Slots(Arc<Grid>),
    /// A page around the captured points.
    AroundPoints,
}

impl Seen {
    fn agrees(&self, other: &Seen) -> bool {
        match (self, other) {
            (Seen::Known, Seen::Known) | (Seen::AroundPoints, Seen::AroundPoints) => true,
            (Seen::Slots(a), Seen::Slots(b)) => a.agrees(b),
            _ => false,
        }
    }
}

/// How it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Opened {
    /// The page is open. Where to click for slots 1 to 20.
    Yes {
        points: Vec<Option<Point>>,
        /// The slots on the page, or `None` if only the captured points are known.
        grid: Option<Arc<Grid>>,
    },
    No {
        /// What went wrong, for the user.
        problem: String,
        /// Whether something of the menu was seen, so that it has to be closed.
        close: bool,
    },
}

/// One try to open the page.
#[derive(Debug)]
pub(crate) struct Opening {
    menu: MenuTiming,
    stage: Stage,
    /// Fixed once the wait for the inventory is over.
    limit: Instant,
    inventory_seen: bool,
    waiting: Waiting,
    looks: u32,
    /// The loadout key comes up then.
    key_until: Option<Instant>,
    presses: u32,
    /// Not before this.
    press_at: Instant,
    /// No click before this.
    click_at: Instant,
    /// When the last picture was asked for.
    asked_at: Instant,
    /// The last picture was asked for when the next press was already due. The first
    /// press takes any.
    fresh: bool,
    /// And there was no page on it.
    closed: bool,
    /// How long to look for the page.
    pub page_limit: Duration,
    /// The highest slot that will be clicked.
    pub highest: usize,
    saved: Option<FoundSlots>,
    by_hand: Vec<(u8, Point)>,
    game: Option<Area>,
    /// The saved slots, if they are for this window.
    known: Option<Arc<Grid>>,
    /// What the last pictures showed, and since when.
    steady: Option<(Instant, Seen)>,
    /// Some slots were seen in this try.
    page_seen: bool,
    /// What the last picture showed instead of the page.
    best: Option<String>,
}

impl Opening {
    /// Presses the inventory key. `saved` are slots from before, and `by_hand` click
    /// points of the user, on the screen.
    pub fn begin(
        core: &mut Core,
        menu: MenuTiming,
        saved: Option<FoundSlots>,
        by_hand: Vec<(u8, Point)>,
        now: Instant,
    ) -> Self {
        core.press(menu.inventory_key);
        Self {
            menu,
            stage: Stage::InventoryDown {
                until: after(now, menu.hold()),
            },
            limit: now,
            inventory_seen: false,
            waiting: Waiting::Pause(now),
            looks: 0,
            key_until: None,
            presses: 0,
            press_at: now,
            click_at: now,
            asked_at: now,
            fresh: true,
            closed: false,
            page_limit: PAGE_LIMIT,
            highest: 0,
            saved,
            by_hand,
            game: None,
            known: None,
            steady: None,
            page_seen: false,
            best: None,
        }
    }

    /// The window that the pictures were of.
    pub fn game(&self) -> Option<Area> {
        self.game
    }

    /// Does one due thing. Returns whether there may be more to do at `now`, or how
    /// it ended.
    pub fn advance(&mut self, core: &mut Core, now: Instant) -> Result<bool, Opened> {
        match self.stage {
            Stage::InventoryDown { until } if now >= until => {
                core.release(self.menu.inventory_key);
                let limit = self.menu.inventory_watch.unwrap_or(INVENTORY_LIMIT);
                self.stage = Stage::InventoryWatch {
                    sample: None,
                    sample_at: now,
                    until: after(now, limit),
                };
            }
            Stage::InventoryWatch { until, .. } if now >= until => self.look_for_page(now),
            Stage::InventoryWatch {
                sample: None,
                sample_at,
                until,
            } if now >= sample_at => {
                self.stage = Stage::InventoryWatch {
                    sample: Some(core.request_sample(SampleArea::Inventory)),
                    sample_at: after(now, INVENTORY_CHECK),
                    until,
                };
            }
            Stage::Page => return self.page_step(core, now),
            Stage::InventoryAgain { until, .. } if now >= until => return Err(self.give_up()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn look_for_page(&mut self, now: Instant) {
        let settled = after(now, self.menu.inventory_settle);
        self.stage = Stage::Page;
        self.waiting = Waiting::Pause(now);
        self.press_at = settled;
        self.click_at = now;
        self.limit = after(settled, self.page_limit);
    }

    fn page_step(&mut self, core: &mut Core, now: Instant) -> Result<bool, Opened> {
        if self.key_until.is_some_and(|until| now >= until) {
            self.key_until = None;
            core.release(self.menu.loadout_key);
        } else if now >= self.end() {
            core.release(self.menu.loadout_key);
            if self.inventory_seen || self.page_seen {
                return Err(self.give_up());
            }
            // Pictures that are still on their way do not matter any more.
            self.waiting = Waiting::Pause(now);
            self.stage = Stage::InventoryAgain {
                sample: core.request_sample(SampleArea::Inventory),
                until: after(now, INVENTORY_AGAIN),
            };
        } else if self.press_due().is_some_and(|due| now >= due) {
            if self.presses > 0 && after(now, LAST_PRESS) > self.limit {
                // Too late. It only goes on looking.
                self.closed = false;
                return Ok(true);
            }
            core.press(self.menu.loadout_key);
            let up = after(now, self.menu.hold());
            self.key_until = Some(up);
            let settle = match self.presses {
                0 => self.menu.loadout_settle,
                _ => self.menu.loadout_settle.max(CLOSING),
            };
            self.presses += 1;
            self.press_at = after(now, PRESS_AGAIN);
            self.click_at = after(up, settle);
            self.fresh = false;
            self.closed = false;
        } else if matches!(self.waiting, Waiting::Pause(until) if now >= until) {
            self.fresh = self.presses == 0 || now >= self.press_at;
            self.asked_at = now;
            self.waiting = Waiting::Image(core.request_image(ImageArea::Loadouts));
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// When it gives up. If the page shows and only the wait after the press is not over,
    /// that is not a reason to.
    fn end(&self) -> Instant {
        match self.steady {
            Some(_) => self.limit.max(after(self.click_at, LAST_LOOK)),
            None => self.limit,
        }
    }

    /// When the loadout key is pressed, unless the page is seen before. `None`
    /// while a newer picture is on its way: the page may be on it.
    fn press_due(&self) -> Option<Instant> {
        let looked = matches!(self.waiting, Waiting::Pause(_));
        let may = self.closed && looked && self.key_until.is_none();
        may.then_some(self.press_at)
    }

    /// Takes an answer. Returns whether it was one for this, or how it ended.
    pub fn see(&mut self, core: &mut Core, event: &Event, now: Instant) -> Result<bool, Opened> {
        match event {
            Event::BorderSample { id, white } if core.accept_sample(*id) => {
                let open = *white >= INVENTORY_POINTS;
                match &mut self.stage {
                    Stage::InventoryWatch { sample, .. } if *sample == Some(*id) => {
                        *sample = None;
                        if open {
                            self.inventory_seen = true;
                            self.look_for_page(now);
                        }
                    }
                    Stage::InventoryAgain { sample, .. } if *sample == *id => {
                        self.inventory_seen = open;
                        return Err(self.give_up());
                    }
                    _ => {}
                }
            }
            Event::Image { id, image } if self.waiting == Waiting::Image(*id) => {
                core.accept_sample(*id);
                if self.game != Some(image.game()) {
                    self.game = Some(image.game());
                    self.known = self.saved_grid(image.game());
                }
                self.looks += 1;
                self.waiting = Waiting::Search(core.search_slots(Work::Page {
                    image: Arc::clone(image),
                    known: self.known.clone(),
                    by_hand: self.by_hand.clone(),
                    thorough: self.looks.is_multiple_of(THOROUGH),
                }));
            }
            // Also the answer to a search that failed.
            Event::ImageFailed { id }
                if [Waiting::Image(*id), Waiting::Search(*id)].contains(&self.waiting) =>
            {
                core.accept_sample(*id);
                self.best = None;
                self.closed = false;
                self.waiting = Waiting::Pause(after(now, FAILED_GAP));
            }
            Event::SlotsSeen { id, seen } if self.waiting == Waiting::Search(*id) => {
                core.accept_sample(*id);
                self.waiting = Waiting::Pause(after(now, LOOK_GAP));
                return self.see_page(&seen.0, now);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn see_page(&mut self, page: &Page, now: Instant) -> Result<bool, Opened> {
        self.closed = false;
        let seen = match page {
            Page::Known => Seen::Known,
            Page::Found(grid) => Seen::Slots(Arc::new(grid.clone())),
            Page::ByHand => Seen::AroundPoints,
            Page::Closed(best) => {
                self.steady = None;
                self.best = Some(best.clone());
                // An older one could be from before the page opened.
                self.closed = self.fresh;
                return Ok(true);
            }
        };
        self.page_seen = true;
        let since = match self.steady.take() {
            Some((since, before)) if before.agrees(&seen) => since,
            _ => now,
        };
        let steady = matches!(seen, Seen::Known) || now >= since + STEADY;
        // After a repeated press, an older picture can show the page before it closed.
        let shown_at = if self.presses > 1 { self.asked_at } else { now };
        if steady && shown_at >= self.click_at && self.key_until.is_none() {
            return Err(self.open(seen));
        }
        self.steady = Some((since, seen));
        Ok(true)
    }

    fn saved_grid(&self, game: Area) -> Option<Arc<Grid>> {
        // There may be more by now.
        let useful = |saved: &&FoundSlots| saved.fits(game) && saved.points.len() >= self.highest;
        let saved = self.saved.as_ref().filter(useful)?;
        let points = saved.points.iter().map(|point| on_screen(*point, game));
        Grid::from_slots(points.collect()).map(Arc::new)
    }

    fn open(&self, seen: Seen) -> Opened {
        let grid = match seen {
            Seen::Known => self.known.clone(),
            Seen::Slots(grid) => Some(grid),
            Seen::AroundPoints => None,
        };
        let mut points = vec![None; SLOT_COUNT];
        if let Some(grid) = &grid {
            for (point, slot) in points.iter_mut().zip(&grid.slots) {
                *point = Some(*slot);
            }
        } else {
            for (number, by_hand) in &self.by_hand {
                if let Some(point) = points.get_mut(usize::from(*number).wrapping_sub(1)) {
                    *point = Some(*by_hand);
                }
            }
        }
        Opened::Yes { points, grid }
    }

    fn give_up(&self) -> Opened {
        // A key press without knowing that it is open could open it instead.
        let inventory = if self.inventory_seen {
            "The inventory opened"
        } else {
            "The inventory was not recognised and may still be open"
        };
        let presses = match self.presses {
            1 => "once".to_owned(),
            n => format!("{n} times"),
        };
        let problem = if self.page_seen {
            "The loadout page opened, but its slots did not keep still.".to_owned()
        } else if let Some(best) = &self.best {
            format!(
                "The loadout page did not open. {inventory}, and the loadout key was pressed \
                 {presses}. Best match: {best}."
            )
        } else {
            format!("The loadout page was not seen: the screen could not be read. {inventory}.")
        };
        Opened::No {
            problem,
            close: self.inventory_seen || self.page_seen,
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        match self.stage {
            Stage::InventoryDown { until } => Some(until),
            Stage::InventoryWatch {
                sample: None,
                sample_at,
                until,
            } => Some(until.min(sample_at)),
            Stage::InventoryWatch { until, .. } | Stage::InventoryAgain { until, .. } => {
                Some(until)
            }
            Stage::Page => {
                let pause = match self.waiting {
                    Waiting::Pause(until) => Some(until),
                    Waiting::Image(_) | Waiting::Search(_) => None,
                };
                let others = [pause, self.press_due(), self.key_until];
                others.into_iter().flatten().chain([self.end()]).min()
            }
        }
    }
}
