//! A simulated game that carries out actions and checks they make sense.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use limiter_macros::*;

pub const LMB: Input = Input::Mouse(MouseButton::Left);
pub const ORIGIN: Point = Point { x: 0, y: 0 };
pub const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
pub const WHITE: Rgb = Rgb {
    r: 255,
    g: 255,
    b: 255,
};
pub const BLOCK_3074_UL: Module = Module::Block(Port::P3074, Direction::Up);
pub const BLOCK_3074_DL: Module = Module::Block(Port::P3074, Direction::Down);
pub const BLOCK_27K_UL: Module = Module::Block(Port::P27K, Direction::Up);
pub const BLOCK_7500: Module = Module::Block(Port::P7500, Direction::Down);

pub fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// A small seeded generator, so that a failure can be repeated by its seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// From 0 up to `n`, not including `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        assert!(n > 0);
        self.next() % n
    }

    /// From `lo` to `hi`, both included.
    pub fn between(&mut self, lo: u64, hi: u64) -> u64 {
        assert!(lo <= hi);
        lo + self.below(hi - lo + 1)
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// The game window in the swap tests, at half the reference size.
pub const WINDOW: Area = Area {
    x: 100,
    y: 50,
    width: 1280,
    height: 720,
};
const SLOT_PITCH: i32 = 64;
const SLOT_SIZE: i32 = 58;

/// The middle of a loadout slot, from 1 to 20 in four columns.
pub fn point(slot: u8) -> Point {
    let index = i32::from(slot) - 1;
    Point {
        x: WINDOW.x + 79 + index % 4 * SLOT_PITCH,
        y: WINDOW.y + 258 + index / 4 * SLOT_PITCH,
    }
}

/// The slot at a place on the screen.
pub fn slot_at(place: Point) -> u8 {
    let inside = |slot: &u8| {
        let middle = point(*slot);
        middle.x.abs_diff(place.x) <= 2 && middle.y.abs_diff(place.y) <= 2
    };
    (1..=20)
        .find(inside)
        .unwrap_or_else(|| panic!("no slot at {place:?}"))
}

pub const F1: Input = Input::Key(0x70);
pub const LEFT_KEY: Input = Input::Key(0x25);

/// How the simulated inventory and loadout page behave.
#[derive(Clone, Debug)]
pub struct Menu {
    /// Whether the inventory key does anything.
    pub inventory_works: bool,
    /// Presses of the loadout key that do nothing. One more opens the page, and the
    /// next one closes it again.
    pub deaf: usize,
    /// From the press to the page, in ms, and how long it then slides.
    pub page_delay: u64,
    pub slides: u64,
    /// Never keeps still.
    pub trembles: bool,
    pub slots: usize,
    pub picture: Picture,
    /// The game ignores the loadout key while it is opening the page. Otherwise that
    /// closes it again.
    pub ignores_while_opening: bool,
    /// The page still shows for so many ms after the press that closes it. Clicks on
    /// it are lost then.
    pub fades: u64,
    fades_until: u64,
    open: bool,
    presses: usize,
    page_since: Option<u64>,
}

impl Menu {
    fn new() -> Self {
        Self {
            inventory_works: true,
            deaf: 0,
            page_delay: 0,
            slides: 0,
            trembles: false,
            slots: 20,
            picture: Picture::Good,
            ignores_while_opening: false,
            fades: 0,
            fades_until: 0,
            open: false,
            presses: 0,
            page_since: None,
        }
    }

    fn press(&mut self, input: Input, time: u64) {
        if input == F1 && self.inventory_works {
            self.open = !self.open;
            self.page_since = None;
        } else if input == LEFT_KEY && self.open {
            self.presses += 1;
            let opening = self.page_since.is_some_and(|since| time < since);
            if self.presses > self.deaf && !(opening && self.ignores_while_opening) {
                self.page_since = match self.page_since {
                    Some(since) => {
                        if time >= since {
                            self.fades_until = time + self.fades;
                        }
                        None
                    }
                    None => Some(time + self.page_delay),
                };
            }
        }
    }

    /// The user closes it.
    pub fn close(&mut self) {
        self.open = false;
        self.page_since = None;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn page_is_open(&self, time: u64) -> bool {
        self.page_since.is_some_and(|since| time >= since)
    }

    fn draw(&self, time: u64) -> Arc<ScreenImage> {
        let since = self.page_since.filter(|since| time >= *since);
        let left = since.map_or(0, |since| self.slides.saturating_sub(time - since));
        let shift = i32::try_from(left / 10).unwrap();
        let shift = shift + i32::from(self.trembles && time / 20 % 2 == 0) * 6;
        let shows = since.is_some() || time < self.fades_until;
        loadout_page(shows.then_some(shift), self.slots)
    }
}

/// The screen with the loadout page, this far to the left of where it belongs, or
/// without. Equal pictures are only drawn once.
pub fn loadout_page(shift: Option<i32>, slots: usize) -> Arc<ScreenImage> {
    type Drawn = BTreeMap<(Option<i32>, usize), Arc<ScreenImage>>;
    static DRAWN: Mutex<Drawn> = Mutex::new(BTreeMap::new());
    let mut drawn = DRAWN.lock().unwrap();
    let image = drawn.entry((shift, slots)).or_insert_with(|| {
        let area = ImageArea::Loadouts.area(WINDOW).unwrap();
        let count = usize::try_from(area.width * area.height).unwrap();
        let mut gray = vec![if shift.is_some() { 50 } else { 90 }; count];
        let mut fill = |x: i32, y: i32, size: i32, level: u8| {
            for y in y - area.y..y - area.y + size {
                for x in (x - area.x).max(0)..x - area.x + size {
                    gray[usize::try_from(y * area.width + x).unwrap()] = level;
                }
            }
        };
        // Weapons.
        for row in 0..5 {
            fill(WINDOW.x + 320, WINDOW.y + 230 + 84 * row, 64, 190);
            fill(WINDOW.x + 322, WINDOW.y + 232 + 84 * row, 60, 60);
        }
        if let Some(shift) = shift {
            for (slot, level) in (1..).zip([30, 140, 90, 200, 60].iter().cycle()).take(slots) {
                let Point { x, y } = point(slot);
                let (x, y) = (x - shift - SLOT_SIZE / 2, y - SLOT_SIZE / 2);
                fill(x, y, SLOT_SIZE, 197);
                fill(x + 2, y + 2, SLOT_SIZE - 4, *level);
                fill(x + 18, y + 14, 20, 240);
            }
        }
        let rgb = gray.into_iter().flat_map(|level| [level; 3]).collect();
        Arc::new(ScreenImage::new(area, WINDOW, rgb).unwrap())
    });
    Arc::clone(image)
}

/// Does the real search, once for equal pictures.
pub fn search_slots(work: &SlotSearch) -> SlotsSeen {
    static DONE: Mutex<Vec<(SlotSearch, SlotsSeen)>> = Mutex::new(Vec::new());
    let mut done = DONE.lock().unwrap();
    if let Some((_, seen)) = done.iter().find(|(other, _)| other == work) {
        return seen.clone();
    }
    let seen = work.run();
    done.push((work.clone(), seen.clone()));
    seen
}

/// How the simulated screen answers pixel requests.
#[derive(Clone, Copy)]
pub enum Screen {
    /// Never answers.
    Silent,
    /// Always this colour.
    Fixed(Rgb),
    /// Changes colour once per click on a loadout different from the last one.
    PerSwap,
}

pub struct World {
    pub t0: Instant,
    pub now: Instant,
    pub log: Vec<(u64, Action)>,
    pub held: BTreeSet<Input>,
    pub suspended: bool,
    pub modules: BTreeMap<Module, bool>,
    /// States the modules must return to.
    pub expected: BTreeMap<Module, bool>,
    pub screen: Screen,
    /// Answers questions about loadout slots. A slot flashes after this many
    /// clicks on it.
    pub flash_after: Option<u32>,
    /// The inventory shows this many ms after the start. `None` = the app does
    /// not answer.
    pub inventory_opens: Option<u64>,
    /// Answers questions about the energy weapons.
    pub guns: Option<Guns>,
    /// The loadout page, if there are no `guns`.
    pub menu: Menu,
    /// Every answer comes this many ms after it was asked for, and shows how it was
    /// then.
    pub latency: u64,
    /// So many searches for loadout slots fail first.
    pub failed_searches: usize,
    /// Answers on their way, and when they arrive.
    coming: Vec<(u64, Event)>,
    /// The game takes a click where the pointer was this many ms ago.
    pub pointer_lag: u64,
    /// Where the game took each click while the page was open.
    pub taken: Vec<Point>,
    /// Clicks that equip nothing, counted from 0.
    pub deaf: BTreeSet<usize>,
    clicks: usize,
    clicks_here: u32,
    mouse: Point,
    moves: Vec<(u64, Point)>,
    equipped: Option<Point>,
    swaps: u32,
}

impl World {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            t0: now,
            now,
            log: Vec::new(),
            held: BTreeSet::new(),
            suspended: false,
            modules: BTreeMap::new(),
            expected: BTreeMap::new(),
            screen: Screen::Silent,
            flash_after: None,
            inventory_opens: Some(0),
            guns: None,
            menu: Menu::new(),
            latency: 0,
            failed_searches: 0,
            coming: Vec::new(),
            pointer_lag: 0,
            taken: Vec::new(),
            deaf: BTreeSet::new(),
            clicks: 0,
            clicks_here: 0,
            mouse: ORIGIN,
            moves: Vec::new(),
            equipped: None,
            swaps: 0,
        }
    }

    pub fn elapsed(&self) -> u64 {
        u64::try_from((self.now - self.t0).as_millis()).unwrap()
    }

    pub fn is_on(&self, module: Module) -> bool {
        self.modules
            .get(&module)
            .copied()
            .unwrap_or(matches!(module, Module::Buffering(_)))
    }

    /// Carries out actions, panicking on any that make no sense.
    pub fn apply(&mut self, m: &mut dyn Macro, actions: Vec<Action>) {
        let time = self.elapsed();
        let mut answers = Vec::new();
        for action in actions {
            if let Some(guns) = &mut self.guns {
                answers.extend(guns.see(&action, time));
            }
            match action {
                Action::RequestImage { id, .. } if self.guns.is_none() => {
                    answers.extend(match self.menu.picture {
                        Picture::Good => Some(Event::Image {
                            id,
                            image: self.menu.draw(time),
                        }),
                        Picture::Failed => Some(Event::ImageFailed { id }),
                        Picture::Never => None,
                    });
                }
                Action::SearchSlots { id, .. } if self.failed_searches > 0 => {
                    self.failed_searches -= 1;
                    answers.push(Event::ImageFailed { id });
                }
                Action::SearchSlots { id, ref search } => {
                    let seen = search_slots(search);
                    answers.push(Event::SlotsSeen { id, seen });
                }
                Action::Press(input) => {
                    assert!(self.held.insert(input), "pressed twice");
                    self.menu.press(input, time);
                    if input == LMB {
                        self.clicked_here();
                    }
                }
                Action::PressIfUp(input) => assert!(self.held.insert(input), "pressed twice"),
                Action::Release(input) => assert!(self.held.remove(&input), "was not held"),
                Action::SuspendGame => {
                    assert!(!self.suspended, "suspended twice");
                    self.suspended = true;
                }
                Action::ResumeGame => {
                    assert!(self.suspended, "was not suspended");
                    self.suspended = false;
                }
                Action::SetModule { module, on } => {
                    assert_ne!(self.is_on(module), on, "{module:?} was already {on}");
                    self.modules.insert(module, on);
                }
                Action::MoveMouse(to) => {
                    if self.mouse != to {
                        self.clicks_here = 0;
                    }
                    self.mouse = to;
                    self.moves.push((time, to));
                }
                Action::Click(_) => {
                    assert!(self.menu.page_is_open(time), "no page at {time} ms");
                    self.clicked_here();
                }
                Action::RequestSample {
                    id,
                    area: SampleArea::SlotBorder(point),
                } => {
                    let white = if self.mouse == point { 7 } else { 3 };
                    if self.flash_after.is_some() {
                        answers.push(Event::BorderSample { id, white });
                    }
                }
                Action::RequestSample {
                    id,
                    area: SampleArea::SlotCenter(point),
                } => {
                    assert_eq!(point, self.mouse);
                    if let Some(after) = self.flash_after {
                        let color = if self.clicks_here >= after {
                            WHITE
                        } else {
                            BLACK
                        };
                        answers.push(Event::PixelSample { id, color });
                    }
                }
                Action::RequestSample {
                    id,
                    area: SampleArea::Inventory,
                } => {
                    if let Some(opens) = self.inventory_opens {
                        let there = self.guns.is_some() || self.menu.open;
                        let white = if time >= opens && there { 5 } else { 4 };
                        answers.push(Event::BorderSample { id, white });
                    }
                }
                Action::RequestSample { id, .. } => {
                    let color = match self.screen {
                        Screen::Silent => None,
                        Screen::Fixed(color) => Some(color),
                        Screen::PerSwap if self.swaps % 2 == 0 => Some(BLACK),
                        Screen::PerSwap => Some(WHITE),
                    };
                    answers.extend(color.map(|color| Event::PixelSample { id, color }));
                }
                _ => {}
            }
            self.log.push((time, action));
        }
        if self.latency > 0 {
            let at = time + self.latency;
            self.coming.extend(answers.into_iter().map(|a| (at, a)));
            return;
        }
        for answer in answers {
            self.send(m, answer);
        }
    }

    fn clicked_here(&mut self) {
        self.clicks_here += 1;
        let time = self.elapsed();
        let mut before = self.moves.iter().rev();
        let seen = before.find(|(at, _)| at + self.pointer_lag <= time);
        let place = seen.map_or(ORIGIN, |(_, place)| *place);
        if self.guns.is_none() && self.menu.page_is_open(time) {
            self.taken.push(place);
            // The slots are in the left part of the window. A click beside them closes
            // the page.
            if !(WINDOW.x..WINDOW.x + 310).contains(&place.x) {
                self.menu.page_since = None;
                return;
            }
        }
        self.clicks += 1;
        if self.equipped != Some(place) && !self.deaf.contains(&(self.clicks - 1)) {
            self.equipped = Some(place);
            self.swaps += 1;
        }
    }

    pub fn start(&mut self, m: &mut dyn Macro) {
        let actions = m.start(self.now);
        self.apply(m, actions);
    }

    pub fn cancel(&mut self, m: &mut dyn Macro) {
        let actions = m.cancel(self.now);
        self.apply(m, actions);
    }

    pub fn send(&mut self, m: &mut dyn Macro, event: Event) {
        let actions = m.on_event(&event, self.now);
        self.apply(m, actions);
    }

    pub fn down(&mut self, m: &mut dyn Macro, input: Input) {
        self.input(m, input, true, ORIGIN);
    }

    pub fn tap(&mut self, m: &mut dyn Macro, input: Input) {
        self.input(m, input, true, ORIGIN);
        self.input(m, input, false, ORIGIN);
    }

    pub fn input(&mut self, m: &mut dyn Macro, input: Input, down: bool, cursor: Point) {
        self.send(
            m,
            Event::Input {
                input,
                down,
                cursor,
            },
        );
    }

    pub fn packet(&mut self, m: &mut dyn Macro, port: Port, direction: Direction, size: u32) {
        let at = self.now;
        self.send(
            m,
            Event::Packet {
                port,
                direction,
                size,
                at,
            },
        );
    }

    /// An outgoing 7500 packet, which is what an item swap looks like.
    pub fn item_swap(&mut self, m: &mut dyn Macro) {
        self.packet(m, Port::P7500, Direction::Up, 400);
    }

    /// The user or engine switches a module.
    pub fn user_sets(&mut self, m: &mut dyn Macro, module: Module, on: bool) {
        self.modules.insert(module, on);
        self.expected.insert(module, on);
        self.send(m, Event::Module { module, on });
    }

    /// When the next answer arrives that is on its way.
    pub fn next_answer(&self) -> Option<u64> {
        self.coming.iter().map(|(at, _)| *at).min()
    }

    /// Polls at each deadline and delivers answers up to `time` ms after the start.
    pub fn run_to(&mut self, m: &mut dyn Macro, time: u64) {
        let end = self.t0 + ms(time);
        let mut polls = 0;
        loop {
            let due = m.next_deadline().filter(|due| *due <= end);
            // The first of those that arrive next.
            let next = (0..self.coming.len()).min_by_key(|index| self.coming[*index].0);
            let next = next.filter(|index| {
                let at = self.t0 + ms(self.coming[*index].0);
                at <= end && due.is_none_or(|due| at <= due)
            });
            if let Some(index) = next {
                let (at, answer) = self.coming.remove(index);
                self.now = self.now.max(self.t0 + ms(at));
                self.send(m, answer);
            } else if let Some(due) = due {
                self.now = self.now.max(due);
                let actions = m.poll(self.now);
                self.apply(m, actions);
            } else {
                break;
            }
            polls += 1;
            assert!(polls < 1_000_000, "poll makes no progress");
        }
        self.now = self.now.max(end);
    }

    /// Everything is released, resumed and restored.
    pub fn assert_clean(&self, m: &dyn Macro) {
        let time = self.elapsed();
        assert!(self.held.is_empty(), "held at {time} ms: {:?}", self.held);
        assert!(!self.suspended, "still suspended at {time} ms");
        for (module, on) in &self.modules {
            let default = matches!(module, Module::Buffering(_));
            let expected = self.expected.get(module).copied().unwrap_or(default);
            assert_eq!(*on, expected, "{module:?} not restored at {time} ms");
        }
        assert_eq!(m.next_deadline(), None, "still has a deadline");
    }

    pub fn times(&self, wanted: impl Fn(&Action) -> bool) -> Vec<u64> {
        self.log
            .iter()
            .filter(|(_, action)| wanted(action))
            .map(|(time, _)| *time)
            .collect()
    }

    pub fn set_times(&self, module: Module, on: bool) -> Vec<u64> {
        self.times(|action| *action == Action::SetModule { module, on })
    }

    /// Everything pressed, with the times it was held from and to.
    pub fn presses(&self) -> Vec<(Input, u64, u64)> {
        let mut all: Vec<(Input, u64, u64)> = Vec::new();
        for (time, action) in &self.log {
            match *action {
                Action::Press(input) | Action::PressIfUp(input) => all.push((input, *time, *time)),
                Action::Release(input) => {
                    all.iter_mut().rfind(|p| p.0 == input).unwrap().2 = *time;
                }
                _ => {}
            }
        }
        all
    }

    /// Slots clicked, in order.
    pub fn clicked(&self) -> Vec<u8> {
        let mut mouse = ORIGIN;
        let mut all = Vec::new();
        for (_, action) in &self.log {
            match action {
                Action::MoveMouse(to) => mouse = *to,
                Action::Click(_) | Action::Press(LMB) => all.push(slot_at(mouse)),
                _ => {}
            }
        }
        all
    }

    /// How long the pointer rested on a slot before the first press there, for every
    /// slot it was moved to and clicked. It must not leave one within 20 ms of a click.
    pub fn rests(&self) -> Vec<u64> {
        let (mut mouse, mut moved, mut up) = (ORIGIN, None, None);
        let mut all = Vec::new();
        for (time, action) in &self.log {
            match action {
                Action::MoveMouse(to) if *to != mouse => {
                    let stayed = up.is_none_or(|up| time - up >= 20);
                    assert!(stayed, "left right after a click at {time} ms");
                    (mouse, moved) = (*to, Some(*time));
                }
                Action::Click(_) | Action::Press(LMB) => {
                    all.extend(moved.take().map(|moved| time - moved));
                    up = Some(*time);
                }
                Action::Release(LMB) => up = Some(*time),
                _ => {}
            }
        }
        all
    }
}

/// Stops the scenario at every step of `step_ms` up to `total_ms`, once by
/// cancelling and once by losing focus, and checks the clean-up each time.
/// `scenario` starts the macro and plays events up to the given time.
pub fn stop_everywhere<M: Macro>(
    total_ms: u64,
    step_ms: u64,
    scenario: impl Fn(u64) -> (M, World),
) {
    let mut stopped = 0;
    let mut time = 0;
    while time <= total_ms {
        for lose_focus in [false, true] {
            let (mut m, mut world) = scenario(time);
            let was_running = m.status().state == RunState::Running;
            let reason = if lose_focus {
                world.send(&mut m, Event::Focus(false));
                EndReason::FocusLost
            } else {
                world.cancel(&mut m);
                EndReason::Cancelled
            };
            if was_running {
                assert_eq!(m.status().state, RunState::Ended(reason), "at {time} ms");
                stopped += 1;
            }
            world.assert_clean(&m);
            // Nothing may happen after it stopped.
            let count = world.log.len();
            world.run_to(&mut m, time + 10_000);
            let again = m.cancel(world.now);
            assert!(again.is_empty());
            assert_eq!(world.log.len(), count);
        }
        time += step_ms;
    }
    assert!(stopped > 10, "the scenario was hardly ever running");
}

/// A profile with points on every slot, slots 2-4 enabled, ending on 1.
pub fn profile() -> SwapProfile {
    let mut profile = SwapProfile {
        click_delay: ms(60),
        advanced_delay: false,
        reserve_ending: false,
        ..SwapProfile::default()
    };
    for (number, slot) in (1..).zip(&mut profile.slots) {
        slot.point = Some(point(number));
        slot.enabled = (2..=4).contains(&number);
    }
    profile
}

pub const GAME: Area = Area {
    x: 0,
    y: 0,
    width: 2560,
    height: 1440,
};

/// Where the equipped and the other gun are shown.
pub const SLOT: Area = Area {
    x: 628,
    y: 628,
    width: 128,
    height: 128,
};
pub const BESIDE: Area = Area {
    x: 344,
    y: 764,
    ..SLOT
};
/// Where the second one is while a third gun is equipped.
pub const BESIDE_2: Area = Area { x: 480, ..BESIDE };

/// Whether the point is in the middle of the area, give or take a little.
fn near(point: Point, area: Area) -> bool {
    let center = area.center();
    point.x.abs_diff(center.x) <= 4 && point.y.abs_diff(center.y) <= 4
}

/// The energy weapons in the simulated inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weapon {
    Duality,
    Lorentz,
    /// Not one of the two.
    Third,
}

/// Simulates the inventory with Duality and Lorentz Driver.
pub struct Guns {
    pub open: bool,
    pub equipped: Weapon,
    /// The weapons in the grid, by place.
    pub beside: Vec<(Weapon, Area)>,
    /// The place in the grid that changes with the slot, and from when on.
    swap: Option<(usize, Option<u64>)>,
    blocked: bool,
    mouse: Point,
    /// Clicks on a gun.
    pub clicks: Vec<u64>,
    /// What each one was on, what was equipped then, and whether 7500 was held.
    pub targets: Vec<(Weapon, Weapon, bool)>,
    /// How many clicks do nothing, and which, counted from the first.
    pub deaf_clicks: usize,
    pub lost_clicks: Vec<usize>,
    /// The user holds the left button. Clicks do nothing then.
    pub user_holds: bool,
    /// Presses of the inventory key that do nothing, counted from the first.
    pub deaf_presses: Vec<usize>,
    /// The inventory shows, and takes clicks, so many ms after the press. And a gun is
    /// equipped so many ms after the server could answer.
    pub opening: u64,
    pub equipping: u64,
    opened: u64,
    pub presses: usize,
    /// Never shows these.
    pub hide_slot: bool,
    pub hide_beside: bool,
    /// The answer to every request for a picture.
    pub picture: Picture,
    /// Finds the guns with the real matcher in a drawn picture. In the order of
    /// [`Weapon`].
    pub icons: Option<[GunIcon; 3]>,
    /// What the last picture showed.
    pictured: GunsSeen,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Picture {
    Good,
    Failed,
    Never,
}

impl Guns {
    pub fn new(lorentz: bool) -> Self {
        let (equipped, other) = if lorentz {
            (Weapon::Lorentz, Weapon::Duality)
        } else {
            (Weapon::Duality, Weapon::Lorentz)
        };
        Self {
            open: false,
            equipped,
            beside: vec![(other, BESIDE)],
            swap: None,
            blocked: false,
            mouse: ORIGIN,
            clicks: Vec::new(),
            targets: Vec::new(),
            deaf_clicks: 0,
            lost_clicks: Vec::new(),
            user_holds: false,
            deaf_presses: Vec::new(),
            opening: 0,
            equipping: 200,
            opened: 0,
            presses: 0,
            hide_slot: false,
            hide_beside: false,
            picture: Picture::Good,
            icons: None,
            pictured: GunsSeen::default(),
        }
    }

    /// Another gun is equipped, and both are in the grid.
    pub fn third() -> Self {
        Self {
            equipped: Weapon::Third,
            beside: vec![(Weapon::Lorentz, BESIDE), (Weapon::Duality, BESIDE_2)],
            ..Self::new(false)
        }
    }

    /// The swap shows some time after the server's answer, which 7500 holds.
    fn settle(&mut self, time: u64) {
        if let Some((place, since)) = &mut self.swap {
            if !self.blocked && since.is_none() {
                *since = Some(time);
            }
            if since.is_some_and(|since| time >= since + self.equipping) {
                std::mem::swap(&mut self.equipped, &mut self.beside[*place].0);
                self.swap = None;
            }
        }
    }

    fn see(&mut self, action: &Action, time: u64) -> Option<Event> {
        self.settle(time);
        match action {
            Action::MoveMouse(to) => self.mouse = *to,
            Action::Press(input) | Action::PressIfUp(input) if *input == F1 => {
                if !self.deaf_presses.contains(&self.presses) {
                    self.open = !self.open;
                    self.opened = time;
                }
                self.presses += 1;
            }
            Action::Press(LMB) => {
                let shows = self.open && time >= self.opened + self.opening;
                assert!(shows, "clicked without the inventory");
                let place = self.beside.iter().position(|(_, at)| near(self.mouse, *at));
                let place = place.unwrap_or_else(|| panic!("clicked at {:?}", self.mouse));
                let number = self.clicks.len();
                self.clicks.push(time);
                let target = self.beside[place].0;
                self.targets.push((target, self.equipped, self.blocked));
                let lost = number < self.deaf_clicks || self.lost_clicks.contains(&number);
                if !lost && !self.user_holds {
                    self.swap = Some((place, None));
                }
            }
            Action::SetModule { module, on } if *module == BLOCK_7500 => {
                self.blocked = *on;
                self.settle(time);
            }
            Action::RequestImage { id, area } => {
                self.pictured = self.known(*area, time);
                return match self.picture {
                    Picture::Good => Some(Event::Image {
                        id: *id,
                        image: std::sync::Arc::new(self.draw(*area, time)),
                    }),
                    Picture::Failed => Some(Event::ImageFailed { id: *id }),
                    Picture::Never => None,
                };
            }
            Action::SearchImage { id, search } => {
                let seen = if self.icons.is_some() {
                    search.run()
                } else {
                    self.pictured
                };
                return Some(Event::GunsSeen { id: *id, seen });
            }
            _ => {}
        }
        None
    }

    /// The guns that show in the area asked for, and where.
    fn shown(&self, area: ImageArea, time: u64) -> Vec<(Weapon, Area)> {
        let mut all = Vec::new();
        if time < self.opened + self.opening {
            return all;
        }
        if self.open && !self.hide_slot {
            all.push((self.equipped, SLOT));
        }
        // The others only show with the mouse on the slot or on one of them.
        let mut places = self.beside.iter().map(|(_, at)| *at).chain([SLOT]);
        let hovered = places.any(|at| near(self.mouse, at));
        if self.open && area == ImageArea::EnergyGuns && hovered && !self.hide_beside {
            all.extend(&self.beside);
        }
        all
    }

    /// What the matcher would find, without the work.
    fn known(&self, area: ImageArea, time: u64) -> GunsSeen {
        let mut seen = GunsSeen::default();
        for (weapon, area) in self.shown(area, time) {
            let gun = match weapon {
                Weapon::Duality => &mut seen.duality,
                Weapon::Lorentz => &mut seen.lorentz,
                Weapon::Third => continue,
            };
            gun.area = Some(area);
            // The one beside the slot is what the macro asks for.
            gun.score = if area == SLOT { 800 } else { 900 };
        }
        seen
    }

    fn draw(&self, part: ImageArea, time: u64) -> ScreenImage {
        let mut area = part.area(GAME).unwrap();
        if self.icons.is_none() {
            // Nobody looks at it.
            (area.width, area.height) = (1, 1);
        }
        let size = usize::try_from(area.width * area.height * 3).unwrap();
        let mut rgb = vec![25; size];
        for (weapon, at) in self.shown(part, time) {
            let Some(icons) = &self.icons else { break };
            let icon = icons[weapon as usize].rgb();
            for y in at.y.max(area.y)..(at.y + at.height).min(area.y + area.height) {
                for x in at.x.max(area.x)..(at.x + at.width).min(area.x + area.width) {
                    let from = ((y - at.y) * 96 / at.height * 96 + (x - at.x) * 96 / at.width) * 3;
                    let to = ((y - area.y) * area.width + x - area.x) * 3;
                    let (from, to) = (usize::try_from(from).unwrap(), usize::try_from(to).unwrap());
                    rgb[to..to + 3].copy_from_slice(&icon[from..from + 3]);
                }
            }
        }
        ScreenImage::new(area, GAME, rgb).unwrap()
    }
}
