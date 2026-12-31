//! Opens the loadout page and finds the slots on it. Used by [`SwapMacro`] and
//! [`SlotFinder`].
//!
//! The inventory key comes first. Once the inventory is seen, or after a short
//! wait, it looks for the page all the time, and presses the loadout key only while
//! a picture taken since the last press shows no page. A second press could close a
//! page that is open.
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
/// Everything together takes no longer than this,
const TOTAL_LIMIT: Duration = Duration::from_millis(3000);
/// but there is at least this long after the wait for the inventory.
const PAGE_LIMIT: Duration = Duration::from_millis(1500);
/// From one press of the loadout key to the next.
const PRESS_AGAIN: Duration = Duration::from_millis(450);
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
    begun: Instant,
    inventory_seen: bool,
    waiting: Waiting,
    looks: u32,
    /// The loadout key comes up then.
    key_until: Option<Instant>,
    presses: u32,
    /// Not before this.
    press_at: Instant,
    click_at: Instant,
    /// The last picture was asked for after the last press.
    fresh: bool,
    /// And there was no page on it.
    closed: bool,
    /// At least this long after the wait for the inventory.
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
            begun: now,
            inventory_seen: false,
            waiting: Waiting::Pause(now),
            looks: 0,
            key_until: None,
            presses: 0,
            press_at: now,
            click_at: now,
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
        self.limit = after(self.begun, TOTAL_LIMIT).max(after(settled, self.page_limit));
    }

    fn page_step(&mut self, core: &mut Core, now: Instant) -> Result<bool, Opened> {
        if self.key_until.is_some_and(|until| now >= until) {
            self.key_until = None;
            core.release(self.menu.loadout_key);
        } else if now >= self.limit {
            core.release(self.menu.loadout_key);
            return Err(self.give_up());
        } else if self.may_press() && now >= self.press_at {
            core.press(self.menu.loadout_key);
            let up = after(now, self.menu.hold());
            self.key_until = Some(up);
            self.presses += 1;
            self.press_at = after(now, PRESS_AGAIN);
            self.click_at = after(up, self.menu.loadout_settle);
            self.fresh = false;
            self.closed = false;
        } else if matches!(self.waiting, Waiting::Pause(until) if now >= until) {
            self.fresh = true;
            self.waiting = Waiting::Image(core.request_image(ImageArea::Loadouts));
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn may_press(&self) -> bool {
        self.closed && self.key_until.is_none()
    }

    /// Takes an answer. Returns whether it was one for this, or how it ended.
    pub fn see(&mut self, core: &mut Core, event: &Event, now: Instant) -> Result<bool, Opened> {
        match event {
            Event::BorderSample { id, white } if core.accept_sample(*id) => {
                if let Stage::InventoryWatch { sample, .. } = &mut self.stage {
                    if *sample == Some(*id) {
                        *sample = None;
                        if *white >= INVENTORY_POINTS {
                            self.inventory_seen = true;
                            self.look_for_page(now);
                        }
                    }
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
            Event::ImageFailed { id } if self.waiting == Waiting::Image(*id) => {
                core.accept_sample(*id);
                self.best = None;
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
                // One from before the last press says nothing.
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
        if steady && now >= self.click_at && self.key_until.is_none() {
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
        let inventory = if self.inventory_seen {
            "The inventory opened"
        } else {
            "The inventory was not recognised"
        };
        let problem = if self.page_seen {
            "The loadout page opened, but its slots did not keep still.".to_owned()
        } else if let Some(best) = &self.best {
            format!(
                "The loadout page did not open. {inventory}, and the loadout key was pressed {} \
                 times. Best match: {best}.",
                self.presses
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
            Stage::InventoryWatch { until, .. } => Some(until),
            Stage::Page => {
                let pause = match self.waiting {
                    Waiting::Pause(until) => Some(until),
                    Waiting::Image(_) | Waiting::Search(_) => None,
                };
                let press = self.may_press().then_some(self.press_at);
                let others = [pause, press, self.key_until];
                others.into_iter().flatten().chain([self.limit]).min()
            }
        }
    }
}
