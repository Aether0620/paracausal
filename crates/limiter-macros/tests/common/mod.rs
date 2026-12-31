//! A simulated game that carries out actions and checks they make sense.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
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
pub const SLOW_3074_UL: Module = Module::Slow(Port::P3074, Direction::Up);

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

pub fn point(slot: u8) -> Point {
    Point {
        x: i32::from(slot) * 10,
        y: 500,
    }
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
    clicks_here: u32,
    mouse: Point,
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
            inventory_opens: None,
            guns: None,
            clicks_here: 0,
            mouse: ORIGIN,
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
                Action::Press(input) => {
                    assert!(self.held.insert(input), "pressed twice");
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
                    self.mouse = to;
                    self.clicks_here = 0;
                }
                Action::Click(_) => self.clicked_here(),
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
                        let white = if time >= opens { 5 } else { 4 };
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
        for answer in answers {
            self.send(m, answer);
        }
    }

    fn clicked_here(&mut self) {
        self.clicks_here += 1;
        if self.equipped != Some(self.mouse) {
            self.equipped = Some(self.mouse);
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

    /// Polls at each deadline up to `time` ms after the start.
    pub fn run_to(&mut self, m: &mut dyn Macro, time: u64) {
        let end = self.t0 + ms(time);
        let mut polls = 0;
        while let Some(due) = m.next_deadline().filter(|due| *due <= end) {
            self.now = self.now.max(due);
            let actions = m.poll(self.now);
            self.apply(m, actions);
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
        self.log
            .iter()
            .filter_map(|(_, action)| match action {
                Action::MoveMouse(to) => u8::try_from(to.x / 10).ok(),
                _ => None,
            })
            .collect()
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

pub const F1: Input = Input::Key(0x70);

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
    x: 350,
    y: 763,
    ..SLOT
};

/// Whether the point is in the middle of the area, give or take a little.
fn near(point: Point, area: Area) -> bool {
    let center = area.center();
    point.x.abs_diff(center.x) <= 4 && point.y.abs_diff(center.y) <= 4
}

/// Simulates the inventory with Duality and Lorentz Driver.
pub struct Guns {
    pub open: bool,
    /// Whether Lorentz Driver is equipped, now and after the swap.
    pub lorentz: bool,
    swap: Option<(bool, Option<u64>)>,
    blocked: bool,
    mouse: Point,
    /// Clicks on the other gun, and how many of them do nothing.
    pub clicks: Vec<u64>,
    pub deaf_clicks: usize,
    /// Presses of the inventory key that do nothing, counted from the first.
    pub deaf_presses: Vec<usize>,
    pub presses: usize,
    /// Never shows these.
    pub hide_slot: bool,
    pub hide_beside: bool,
    /// The answer to every request for a picture.
    pub picture: Picture,
    /// Finds the guns with the real matcher in a drawn picture.
    pub icons: Option<[GunIcon; 2]>,
    area: Option<ImageArea>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Picture {
    Good,
    Failed,
    Never,
}

impl Guns {
    pub fn new(lorentz: bool) -> Self {
        Self {
            open: false,
            lorentz,
            swap: None,
            blocked: false,
            mouse: ORIGIN,
            clicks: Vec::new(),
            deaf_clicks: 0,
            deaf_presses: Vec::new(),
            presses: 0,
            hide_slot: false,
            hide_beside: false,
            picture: Picture::Good,
            icons: None,
            area: None,
        }
    }

    /// The swap shows 200 ms after the server's answer, which 7500 holds.
    fn settle(&mut self, time: u64) {
        if let Some((to, since)) = &mut self.swap {
            if !self.blocked && since.is_none() {
                *since = Some(time);
            }
            if since.is_some_and(|since| time >= since + 200) {
                self.lorentz = *to;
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
                }
                self.presses += 1;
            }
            Action::Press(LMB) => {
                assert!(self.open, "clicked without the inventory");
                assert!(near(self.mouse, BESIDE), "{:?}", self.mouse);
                self.clicks.push(time);
                if self.clicks.len() > self.deaf_clicks {
                    self.swap = Some((!self.lorentz, None));
                }
            }
            Action::SetModule { module, on } if *module == BLOCK_7500 => {
                self.blocked = *on;
                self.settle(time);
            }
            Action::RequestImage { id, area } => {
                self.area = Some(*area);
                return match self.picture {
                    Picture::Good => Some(Event::Image {
                        id: *id,
                        image: std::sync::Arc::new(self.draw(*area)),
                    }),
                    Picture::Failed => Some(Event::ImageFailed { id: *id }),
                    Picture::Never => None,
                };
            }
            Action::SearchImage { id, search } => {
                let seen = if self.icons.is_some() {
                    search.run()
                } else {
                    self.known()
                };
                return Some(Event::GunsSeen { id: *id, seen });
            }
            _ => {}
        }
        None
    }

    /// The gun that shows in the area asked for: whether it is Lorentz Driver,
    /// and where.
    fn shown(&self, area: ImageArea) -> Vec<(bool, Area)> {
        let slot = (self.lorentz, SLOT);
        let beside = (!self.lorentz, BESIDE);
        let mut all = Vec::new();
        if self.open && !self.hide_slot {
            all.push(slot);
        }
        // The others only show with the mouse on the slot or on one of them.
        let hovered = near(self.mouse, SLOT) || near(self.mouse, BESIDE);
        if self.open && area == ImageArea::EnergyGuns && hovered && !self.hide_beside {
            all.push(beside);
        }
        all
    }

    /// What the matcher would find, without the work.
    fn known(&self) -> GunsSeen {
        let mut seen = GunsSeen::default();
        for (lorentz, area) in self.shown(self.area.unwrap()) {
            let gun = if lorentz {
                &mut seen.lorentz
            } else {
                &mut seen.duality
            };
            gun.area = Some(area);
            // The one beside the slot is what the macro asks for.
            gun.score = if area == SLOT { 800 } else { 900 };
        }
        seen
    }

    fn draw(&self, part: ImageArea) -> ScreenImage {
        let mut area = part.area(GAME).unwrap();
        if self.icons.is_none() {
            // Nobody looks at it.
            (area.width, area.height) = (1, 1);
        }
        let size = usize::try_from(area.width * area.height * 3).unwrap();
        let mut rgb = vec![25; size];
        for (lorentz, at) in self.shown(part) {
            let Some(icons) = &self.icons else { break };
            let icon = icons[usize::from(lorentz)].rgb();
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
