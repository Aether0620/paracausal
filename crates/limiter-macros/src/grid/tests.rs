use std::time::Instant;

use super::*;
use crate::image::{Area, ImageArea};
use crate::slots::default_slot_points;

/// Where a user clicked in the 20 slots on a real 1920x1080 screen.
const BY_HAND: [(i32, i32); 20] = [
    (137, 403),
    (196, 397),
    (318, 387),
    (400, 399),
    (127, 507),
    (199, 496),
    (295, 490),
    (421, 488),
    (135, 566),
    (213, 562),
    (323, 571),
    (415, 576),
    (111, 656),
    (220, 666),
    (302, 674),
    (400, 672),
    (129, 760),
    (201, 759),
    (321, 766),
    (388, 759),
];

fn by_hand() -> Vec<(u8, Point)> {
    let points = BY_HAND.map(|(x, y)| Point { x, y });
    (1..).zip(points).collect()
}

/// Simple, repeatable random numbers.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, end: i32) -> i32 {
        i32::try_from(self.next() % u64::try_from(end.max(1)).unwrap()).unwrap()
    }

    fn signed(&mut self, most: i32) -> i32 {
        self.below(2 * most + 1) - most
    }
}

/// Brightness values to draw rectangles on.
struct Canvas {
    width: i32,
    height: i32,
    values: Vec<i32>,
}

impl Canvas {
    fn fill(&mut self, [x, y, w, h]: [i32; 4], change: impl Fn(i32) -> i32) {
        for y in y.max(0)..(y + h).min(self.height) {
            for x in x.max(0)..(x + w).min(self.width) {
                let at = usize::try_from(y * self.width + x).unwrap();
                self.values[at] = change(self.values[at]);
            }
        }
    }
}

#[derive(Clone)]
struct Scene {
    game: Area,
    /// Interface size.
    size: f64,
    /// Middle of the first slot, in reference pixels at interface size 1.
    at: (f64, f64),
    columns: usize,
    slots: usize,
    /// Slots that are covered.
    covered: Vec<usize>,
    /// Slots with nothing in them, and a fainter frame.
    empty: Vec<usize>,
    /// How far the page has come in, in percent.
    shown: i32,
    /// The menu is this far from where it should be, in pixels.
    moved: (i32, i32),
    /// Brightness of the frames above what is behind them.
    frame: i32,
    /// The borders are this bright instead, as in the game.
    border: Option<i32>,
    noise: i32,
    /// Percent.
    brightness: i32,
    seed: u64,
    hover: Option<usize>,
    pitch: f64,
    colourful: bool,
    /// Whether all sizes may be tried.
    thorough: bool,
}

impl Scene {
    fn new(width: i32, height: i32) -> Self {
        Self {
            game: Area {
                x: 0,
                y: 0,
                width,
                height,
            },
            size: 1.0,
            // In the middle of what the user clicked.
            at: (158.0, 515.5),
            columns: 4,
            slots: 20,
            covered: Vec::new(),
            empty: Vec::new(),
            shown: 100,
            moved: (0, 0),
            frame: 40,
            border: Some(197),
            noise: 2,
            brightness: 100,
            seed: 7,
            hover: None,
            pitch: PITCH,
            colourful: true,
            thorough: false,
        }
    }

    fn scale(&self) -> f64 {
        Scale::of(self.game).unwrap().factor * self.size
    }

    /// The true middles of the slots.
    fn middles(&self) -> Vec<Point> {
        let menu = Scale::of(self.game).unwrap();
        let place = |index: usize| {
            let (column, row) = (index % self.columns, index / self.columns);
            let x = (self.at.0 + column as f64 * self.pitch) * self.size;
            let y = (self.at.1 + row as f64 * self.pitch) * self.size;
            let (x, y) = menu.place(x, y);
            Point {
                x: x.round() as i32 + self.moved.0,
                y: y.round() as i32 + self.moved.1,
            }
        };
        (0..self.slots).map(place).collect()
    }

    /// A landscape with the page on it, or without.
    fn draw(&self, open: bool) -> Arc<ScreenImage> {
        let area = ImageArea::Loadouts.area(self.game).unwrap();
        let (width, height) = (area.width, area.height);
        let slope = |y: i32| (0..width).map(move |x| 40 + 50 * y / height + 20 * x / width);
        let mut canvas = Canvas {
            width,
            height,
            values: (0..height).flat_map(slope).collect(),
        };
        // Rocks, ships and lights, the same ones in both pictures but moved.
        let mut things = Random(self.seed + 99);
        let shift = if open { 9 } else { 0 };
        for _ in 0..60 {
            let (x, y) = (things.below(width) + shift, things.below(height));
            let (w, h) = (things.below(width / 6), things.below(height / 9));
            let level = things.signed(35);
            canvas.fill([x, y, w, h], |old| old + level);
        }
        if open {
            self.draw_page(&mut canvas, area);
        }
        let mut random = Random(self.seed * 2 + u64::from(open) + 1);
        let mut rgb = Vec::with_capacity(canvas.values.len() * 3);
        for value in canvas.values {
            let value = value * self.brightness / 100;
            for tint in [0, 4, 9] {
                let value = value + tint + random.signed(self.noise);
                rgb.push(u8::try_from(value.clamp(0, 255)).unwrap());
            }
        }
        Arc::new(ScreenImage::new(area, self.game, rgb).unwrap())
    }

    fn draw_page(&self, canvas: &mut Canvas, area: Area) {
        let scale = self.scale();
        let px = |reference: f64| (reference * scale).round() as i32;
        // The page darkens what is behind it.
        canvas.fill([0, 0, area.width, area.height], |old| old * 6 / 10);
        let (size, line) = (
            px(SLOT),
            px(if self.border.is_some() { 4.0 } else { 2.5 }).max(1),
        );
        if let Some(first) = self.middles().first() {
            // The title, in blocks, and a line of text.
            let (x, y) = (first.x - area.x - size / 2, first.y - area.y - size / 2);
            for letter in 0..8 {
                let x = x + px(f64::from(letter) * 30.0);
                canvas.fill([x, y - px(84.0), px(20.0), px(34.0)], |_| 235);
                let hole = [x + px(6.0), y - px(74.0), px(8.0), px(12.0)];
                canvas.fill(hole, |old| old / 3);
            }
            for letter in 0..20 {
                let x = x + px(f64::from(letter) * 11.0);
                canvas.fill([x, y - px(36.0), px(7.0), px(10.0)], |_| 150);
            }
        }
        let mut pointers = Vec::new();
        for (index, middle) in self.middles().into_iter().enumerate() {
            if self.covered.contains(&index) {
                continue;
            }
            let x = middle.x - area.x - (size - 1) / 2;
            let y = middle.y - area.y - (size - 1) / 2;
            let hovered = self.hover == Some(index);
            let empty = self.empty.contains(&index);
            let frame = if empty {
                self.frame * 6 / 10
            } else {
                self.frame
            };
            let frame = (frame + if hovered { 140 } else { 0 }) * self.shown / 100;
            // Behind the slot there is not much to see.
            let behind = canvas.values[usize::try_from(
                (y + size / 2).clamp(0, area.height - 1) * area.width
                    + (x + size / 2).clamp(0, area.width - 1),
            )
            .unwrap()];
            let border = self.border.map(|border| match (hovered, empty) {
                (true, _) => 255,
                (_, true) => border * 6 / 10,
                _ => border,
            });
            let border = border.map(|border| behind + (border - behind) * self.shown / 100);
            canvas.fill([x, y, size, size], |old| border.unwrap_or(old + frame));
            let inner = size - 2 * line;
            canvas.fill([x + line, y + line, inner, inner], |old| {
                8 + border.map_or(old - frame, |_| behind)
            });
            if empty || self.shown < 100 {
                continue;
            }
            let mut icon = Random(self.seed * 31 + index as u64 + 5);
            // Every other one has a background of its own, dark or bright.
            if self.colourful && index % 2 == 0 {
                let level = 10 + icon.below(230);
                canvas.fill([x + line, y + line, inner, inner], |_| level);
            }
            if hovered && self.border.is_some() {
                // Lighter inside, and a second frame 4 of 96 pixels further out.
                canvas.fill([x + line, y + line, inner, inner], |old| old + 60);
                let (out, thin) = (px(5.33), px(1.5).max(1));
                let (left, top, long) = (x - out, y - out, size + 2 * out);
                canvas.fill([left, top, long, thin], |_| 245);
                canvas.fill([left, top + long - thin, long, thin], |_| 245);
                canvas.fill([left, top, thin, long], |_| 245);
                canvas.fill([left + long - thin, top, thin, long], |_| 245);
            }
            // An icon.
            let pointer = hovered.then_some((x + size * 6 / 10, y + size * 6 / 10));
            for _ in 0..5 {
                let (w, h) = (icon.below(size / 2) + 3, icon.below(size / 2) + 3);
                let x = x + size / 5 + icon.below(size / 4);
                let y = y + size / 5 + icon.below(size / 4);
                let level = 60 + icon.below(160);
                canvas.fill([x, y, w, h], |_| level);
            }
            pointers.extend(pointer);
        }
        for (x, y) in pointers {
            for step in 0..px(60.0) {
                canvas.fill([x, y + step, step * 6 / 10, 1], |_| 250);
            }
        }
    }

    fn find(&self) -> Option<Grid> {
        find(&self.draw(true), true).grid
    }

    /// Finds every slot within 2 pixels.
    fn check(&self, name: &str) {
        let look = find(&self.draw(true), self.thorough);
        let grid = look.grid.unwrap_or_else(|| panic!("{name}: {}", look.best));
        let truth = self.middles();
        assert_eq!(grid.slots.len(), truth.len(), "{name}: {}", look.best);
        assert_eq!(grid.columns, self.columns, "{name}: {}", look.best);
        for (found, truth) in grid.slots.iter().zip(&truth) {
            let off = found.x.abs_diff(truth.x).max(found.y.abs_diff(truth.y));
            assert!(off <= 2, "{name}: {found:?} is not {truth:?}");
        }
        let size = (SLOT * self.scale()).round() as i32;
        assert!(grid.size.abs_diff(size) <= 2, "{name}: {}", grid.size);
    }
}

const SCREENS: [(&str, i32, i32); 8] = [
    ("1080p", 1920, 1080),
    ("1440p", 2560, 1440),
    ("4K", 3840, 2160),
    ("21:9", 3440, 1440),
    ("21:9 1080p", 2560, 1080),
    ("32:9", 5120, 1440),
    ("16:10", 1920, 1200),
    ("16:10 1600p", 2560, 1600),
];

fn screen_scene((_, width, height): (&str, i32, i32), slots: usize) -> Scene {
    Scene {
        slots,
        ..Scene::new(width, height)
    }
}

fn size_scene((_, width, height): (&str, i32, i32), size: f64) -> Scene {
    Scene {
        size,
        at: (190.0 / size.max(1.0), 230.0),
        ..Scene::new(width, height)
    }
}

const SIZES: [f64; 8] = [0.62, 0.7, 0.8, 0.9, 1.1, 1.25, 1.4, 1.58];

/// Noise, brightness in percent, and brightness of the frames.
const LOOKS: [(i32, i32, i32); 8] = [
    (0, 100, 40),
    (8, 100, 40),
    (16, 100, 60),
    (2, 40, 40),
    (2, 180, 40),
    (1, 100, 14),
    (4, 60, 90),
    (6, 250, 60),
];

fn look_scene((_, width, height): (&str, i32, i32), look: (i32, i32, i32), seed: u64) -> Scene {
    let (noise, brightness, frame) = look;
    Scene {
        noise,
        brightness,
        frame,
        border: None,
        seed,
        ..Scene::new(width, height)
    }
}

#[test]
fn finds_the_slots_on_every_screen() {
    for (screen, slots) in SCREENS.into_iter().zip([20, 12, 18].into_iter().cycle()) {
        screen_scene(screen, slots).check(&format!("{screen:?}, {slots} slots"));
    }
}

#[test]
fn finds_every_interface_size() {
    for size in SIZES {
        size_scene(SCREENS[0], size).check(&format!("size {size}"));
    }
}

#[test]
fn noise_brightness_and_faint_frames_do_not_matter() {
    for look in LOOKS {
        look_scene(SCREENS[0], look, 1).check(&format!("{look:?}"));
    }
}

/// Everything above in all combinations. Slow without `--release`.
#[test]
#[ignore = "takes minutes in a debug build"]
fn finds_the_slots_in_all_combinations() {
    for screen in SCREENS {
        for slots in [8, 11, 12, 17, 20] {
            screen_scene(screen, slots).check(&format!("{screen:?}, {slots} slots"));
        }
        for size in SIZES {
            size_scene(screen, size).check(&format!("{screen:?}, size {size}"));
        }
        for look in LOOKS {
            for seed in 1..5 {
                let name = format!("{screen:?}, {look:?}, seed {seed}");
                look_scene(screen, look, seed).check(&name);
            }
        }
    }
}

#[test]
fn rows_can_be_missing() {
    for covered in [vec![8, 9, 10, 11], vec![7], vec![2, 3, 9, 14]] {
        let scene = Scene {
            covered: covered.clone(),
            ..Scene::new(2560, 1440)
        };
        scene.check(&format!("without {covered:?}"));
    }
    // The last row has only one.
    let scene = Scene {
        slots: 17,
        ..Scene::new(1920, 1080)
    };
    scene.check("17 slots");
}

#[test]
fn other_pages_are_not_the_loadouts() {
    for seed in 1..8 {
        let nothing = Scene {
            slots: 0,
            seed,
            ..Scene::new(1920, 1080)
        };
        assert_eq!(nothing.find(), None, "nothing there, {seed}");
    }
    let page = Scene::new(2560, 1440);
    for (columns, slots, name) in [(1, 5, "1 column"), (5, 5, "1 row"), (2, 4, "4 slots")] {
        let scene = Scene {
            columns,
            slots,
            ..page.clone()
        };
        assert_eq!(scene.find(), None, "{name}");
    }
    // Squares that are too far apart.
    let wide = Scene {
        pitch: 150.0,
        ..page.clone()
    };
    assert_eq!(wide.find(), None, "another pitch");
    // What the user reads then.
    let few = Scene {
        columns: 2,
        slots: 4,
        ..page
    };
    let best = find(&few.draw(true), true).best;
    assert!(best.contains("2 columns and 2 rows"), "{best}");
    assert!(best.contains("too few squares"), "{best}");
}

#[test]
fn finds_the_page_where_a_user_clicked() {
    let scene = Scene::new(1920, 1080);
    let grid = scene.find().unwrap();
    assert_eq!((grid.columns, grid.slots.len()), (4, 20));
    for ((number, hand), slot) in by_hand().iter().zip(&grid.slots) {
        let off = hand.x.abs_diff(slot.x).max(hand.y.abs_diff(slot.y));
        assert!(off <= 40, "slot {number}: {hand:?} is not in {slot:?}");
    }
}

#[test]
fn other_shapes_are_found() {
    for (columns, slots, at) in [
        (2, 20, (158.0, 150.0)),
        (2, 12, (158.0, 450.0)),
        (3, 18, (158.0, 400.0)),
        (5, 20, (158.0, 500.0)),
        (6, 18, (158.0, 500.0)),
    ] {
        let scene = Scene {
            columns,
            slots,
            at,
            ..Scene::new(1920, 1080)
        };
        scene.check(&format!("{columns} columns, {slots} slots"));
    }
}

/// The menu need not be 16:9 and in the middle.
#[test]
fn the_place_does_not_matter() {
    for (width, height, moved) in [
        (3440, 1440, (-440, 0)),
        (3440, 1440, (-200, 90)),
        (5120, 1440, (-1280, -60)),
        (1920, 1200, (0, -60)),
        (1920, 1200, (30, 60)),
        (1700, 1000, (13, -21)),
    ] {
        let scene = Scene {
            moved,
            ..Scene::new(width, height)
        };
        scene.check(&format!("{width}x{height}, moved by {moved:?}"));
    }
}

#[test]
fn empty_slots_count() {
    for empty in [
        vec![19],
        vec![12, 13, 14, 15, 16, 17, 18, 19],
        vec![3, 8, 9, 14],
    ] {
        for (width, height) in [(1920, 1080), (2560, 1440)] {
            let scene = Scene {
                empty: empty.clone(),
                ..Scene::new(width, height)
            };
            scene.check(&format!("{width}x{height}, {empty:?} are empty"));
        }
    }
}

/// What the click points of a user say, as numbers from 1.
fn seen(image: &ScreenImage, by_hand: &[(u8, Point)], thorough: bool) -> Page {
    page(image, None, by_hand, thorough)
}

#[test]
fn sees_that_the_page_is_open() {
    for seed in 1..6 {
        let scene = Scene {
            seed,
            empty: vec![6, 17, 18, 19],
            ..Scene::new(2560, 1440)
        };
        let (open, closed) = (scene.draw(true), scene.draw(false));
        let Page::Found(grid) = seen(&open, &[], false) else {
            panic!("seed {seed}: not found");
        };
        // The next time it is known.
        let known = Grid::from_slots(grid.slots.clone()).unwrap();
        assert_eq!((known.columns, known.slots.len()), (4, 20));
        assert!(known.size.abs_diff(grid.size) <= 1);
        assert_eq!(page(&open, Some(&known), &[], false), Page::Known);
        // Not while it moves, and with old positions it is found again.
        for moved in [(12, 0), (0, 7), (-9, 0), (-60, 0)] {
            let moving = Scene {
                moved,
                ..scene.clone()
            };
            let moving = page(&moving.draw(true), Some(&known), &[], false);
            assert!(matches!(moving, Page::Found(_)), "seed {seed}: {moving:?}");
        }
        for thorough in [false, true] {
            let seen = page(&closed, Some(&known), &by_hand(), thorough);
            assert!(matches!(seen, Page::Closed(_)), "seed {seed}: {seen:?}");
        }
    }
}

/// Too few slots to be sure where they are, but around what the user clicked.
#[test]
fn points_by_hand_confirm_a_page_that_is_hard_to_read() {
    let points = by_hand();
    let scene = Scene {
        slots: 5,
        columns: 4,
        ..Scene::new(1920, 1080)
    };
    let open = scene.draw(true);
    assert!(matches!(seen(&open, &[], true), Page::Closed(_)));
    assert_eq!(seen(&open, &points[..4], true), Page::ByHand);
    let elsewhere: Vec<_> = points
        .iter()
        .map(|(n, p)| {
            (
                *n,
                Point {
                    x: p.x + 150,
                    y: p.y + 250,
                },
            )
        })
        .collect();
    assert!(matches!(
        seen(&open, &elsewhere[..4], true),
        Page::Closed(_)
    ));
}

#[test]
fn a_bright_landscape_is_not_the_page() {
    let table = default_slot_points(1920, 1080).unwrap();
    let table: Vec<(u8, Point)> = (1..).zip(table).collect();
    let known = Grid::from_slots(Scene::new(1920, 1080).middles()).unwrap();
    let check = |look, seed| {
        let scenery = look_scene(SCREENS[0], look, seed).draw(false);
        let name = format!("{look:?}, seed {seed}");
        assert!(!known.is_in(&scenery), "{name}");
        for thorough in [false, true] {
            let seen = seen(&scenery, &by_hand(), thorough);
            assert!(matches!(seen, Page::Closed(_)), "{name}: {seen:?}");
        }
        // The rest of the search is the same for all points.
        for points in [&by_hand()[7..9], &table[..]] {
            let rating = near_points(&scenery, points);
            assert!(rating < PAGE_MIN, "{name}: {rating}");
        }
    };
    let check = &check;
    std::thread::scope(|scope| {
        for look in LOOKS {
            scope.spawn(move || (1..6).for_each(|seed| check(look, seed)));
        }
    });
}

/// The measurements of a real page in a window of 1907x1021, in other sizes.
#[test]
fn the_real_measurements_are_found_in_every_size() {
    for percent in [62, 75, 90, 100, 110, 125, 133, 150, 175, 200] {
        let real = |value: i32| (value * percent + 50) / 100;
        for brightness in [60, 100, 160] {
            let game = Area {
                x: 0,
                y: 0,
                width: real(1907),
                height: real(1021),
            };
            let area = ImageArea::Loadouts.area(game).unwrap();
            let mut canvas = Canvas {
                width: area.width,
                height: area.height,
                values: vec![50; usize::try_from(area.width * area.height).unwrap()],
            };
            // To the right of the page, with weapons that must not count.
            canvas.fill([real(520), 0, area.width, area.height], |_| 95);
            for row in 0..5 {
                let (x, y, size, line) = (real(480), real(345 + 126 * row), real(96), real(3));
                canvas.fill([x, y, size, size], |_| 190);
                let inner = size - 2 * line;
                canvas.fill([x + line, y + line, inner, inner], |_| 90);
            }
            canvas.fill([0, 0, real(520), area.height], |_| 50);
            canvas.fill([real(73), real(82), real(195), real(28)], |_| 235);
            for y in [151, 1006] {
                canvas.fill([real(73), real(y), real(376), real(2)], |_| 130);
            }
            let mut random = Random(5);
            for index in 0..20 {
                let (column, row) = (index % 4, index / 4);
                let (x, y) = (73 + 96 * column, 342 + 96 * row);
                let (left, top) = (real(x), real(y));
                let (right, bottom) = (real(x + 88), real(y + 88));
                canvas.fill([left, top, right - left, bottom - top], |_| 197);
                let line = real(3);
                let level = 20 + random.below(170);
                let inner = [
                    left + line,
                    top + line,
                    right - left - 2 * line,
                    bottom - top - 2 * line,
                ];
                canvas.fill(inner, |_| level);
                canvas.fill([real(x + 30), real(y + 20), real(30), real(40)], |_| 240);
            }
            // The overlay over three slots.
            canvas.fill([real(60), real(330), real(290), real(110)], |_| 14);
            let bright = |value: i32| u8::try_from((value * brightness / 100).min(255)).unwrap();
            let rgb = canvas.values.iter().flat_map(|v| [bright(*v); 3]).collect();
            let image = ScreenImage::new(area, game, rgb).unwrap();
            let look = find(&image, false);
            let grid = look
                .grid
                .unwrap_or_else(|| panic!("{percent} %, {brightness}: {}", look.best));
            assert_eq!(
                (grid.columns, grid.slots.len()),
                (4, 20),
                "{percent} %: {}",
                look.best
            );
            for (index, slot) in (0..).zip(&grid.slots) {
                let (x, y) = (73 + 44 + 96 * (index % 4), 342 + 44 + 96 * (index / 4));
                let off = slot.x.abs_diff(real(x)).max(slot.y.abs_diff(real(y)));
                assert!(
                    off <= 2,
                    "{percent} %: {slot:?} is not {}, {}",
                    real(x),
                    real(y)
                );
            }
        }
    }
}

/// Weapons and armour: larger squares, further apart, with golden borders.
#[test]
fn guns_and_armour_are_not_the_loadouts() {
    // Weapons in a column, the nine beside the one that is equipped, and armour.
    for (pitch, size, columns, rows) in [(168, 128, 4, 5), (136, 128, 3, 3), (180, 128, 4, 5)] {
        for tint in [[0, 0, 0], [0, -30, -130]] {
            let game = Area {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            };
            let area = ImageArea::Loadouts.area(game).unwrap();
            let mut rgb =
                [70_u8, 74, 82].repeat(usize::try_from(area.width * area.height).unwrap());
            for (column, row) in (0..columns).flat_map(|c| (0..rows).map(move |r| (c, r))) {
                for (dy, dx) in (0..size).flat_map(|y| (0..size).map(move |x| (y, x))) {
                    let edge = dx.min(dy).min(size - 1 - dx).min(size - 1 - dy);
                    let (x, y) = (200 + column * pitch + dx, 420 + row * pitch + dy);
                    let at = usize::try_from((y * area.width + x) * 3).unwrap();
                    for (color, value) in tint.iter().enumerate() {
                        let value = if edge < 4 {
                            200 + value
                        } else {
                            60 + (dx * dy) % 40
                        };
                        rgb[at + color] = u8::try_from(value).unwrap();
                    }
                }
            }
            let image = ScreenImage::new(area, game, rgb).unwrap();
            let look = find(&image, true);
            assert_eq!(look.grid, None, "{pitch}: {}", look.best);
        }
    }
}

/// The mouse can rest on any slot. It has a second frame then, and the pointer
/// covers its lower right corner.
#[test]
fn a_slot_under_the_mouse_does_not_move_the_grid() {
    for (width, height) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
        let calm = Scene::new(width, height).find().unwrap();
        for hover in [0, 1, 3, 4, 6, 9, 15, 16, 18, 19] {
            let scene = Scene {
                hover: Some(hover),
                ..Scene::new(width, height)
            };
            scene.check(&format!("{width}x{height}, mouse on {hover}"));
            let grid = scene.find().unwrap();
            for (now, before) in grid.slots.iter().zip(&calm.slots) {
                let off = now.x.abs_diff(before.x).max(now.y.abs_diff(before.y));
                let most = if width > 3000 { 2 } else { 1 };
                assert!(
                    off <= most,
                    "{width}x{height}, {hover}: {now:?}, {before:?}"
                );
            }
            assert!(calm.is_in(&scene.draw(true)), "{width}x{height}, {hover}");
        }
    }
}

#[test]
fn windows_can_be_anywhere_and_any_size() {
    let mut scene = Scene::new(1600, 900);
    (scene.game.x, scene.game.y) = (-1700, 140);
    scene.check("on the left monitor");
    for (width, height) in [(40, 40), (3, 900), (640, 360), (400, 2000), (9000, 30)] {
        let scene = Scene {
            slots: 0,
            ..Scene::new(width, height)
        };
        assert_eq!(scene.find(), None, "{width}x{height}");
        let far = Point {
            x: i32::MAX,
            y: i32::MIN,
        };
        let image = scene.draw(true);
        let near = Point { x: 1, y: 1 };
        let _ = seen(&image, &[(1, far), (20, far), (3, near)], true);
        if let Some(grid) = Grid::from_slots(vec![far, near]) {
            assert!(!grid.is_in(&image));
        }
    }
}

/// Reads a plain BMP file with 24 or 32 bits per pixel. A small one is a piece from
/// the left edge of a 1920x1080 window. Otherwise it is the window, and only the
/// part that the app would copy is kept.
fn read_bmp(path: &str) -> Arc<ScreenImage> {
    let file = std::fs::read(path).unwrap();
    let number = |at: usize| i32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let place = |value: i32| usize::try_from(value).unwrap();
    let (start, width, height) = (place(number(10)), number(18), number(22));
    let bytes = usize::from(file[28]) / 8;
    assert!(&file[..2] == b"BM" && (bytes == 3 || bytes == 4));
    let piece = Area {
        x: 0,
        y: 0,
        width,
        height: height.abs(),
    };
    let small = width < 1000;
    let game = if small {
        Area {
            width: 1920,
            height: 1080,
            ..piece
        }
    } else {
        piece
    };
    let line = (place(width) * bytes).div_ceil(4) * 4;
    let area = ImageArea::Loadouts.area(game).unwrap();
    let area = if small { piece } else { area };
    let mut rgb = Vec::new();
    for y in area.y..area.y + area.height {
        // Normally from the bottom up.
        let y = if height > 0 { height - 1 - y } else { y };
        for x in area.x..area.x + area.width {
            let at = start + place(y) * line + place(x) * bytes;
            rgb.extend([file[at + 2], file[at + 1], file[at]]);
        }
    }
    Arc::new(ScreenImage::new(area, game, rgb).unwrap())
}

/// Searches real screenshots of the left part of the game window. Never add one to
/// the repository. `LOADOUTS_BMP` has the BMP files, with `;` between them. Without
/// it this does nothing. PowerShell makes them from other files:
///
/// ```text
/// Add-Type -AssemblyName System.Drawing
/// [Drawing.Image]::FromFile($png).Save($bmp, [Drawing.Imaging.ImageFormat]::Bmp)
/// ```
#[test]
fn screenshots() {
    let files = std::env::var("LOADOUTS_BMP").unwrap_or_default();
    for file in files.split(';').filter(|file| !file.is_empty()) {
        let image = read_bmp(file);
        let look = find(&image, false);
        println!("{file}: {}", look.best);
        let grid = look.grid.unwrap();
        for (number, slot) in (1..).zip(&grid.slots) {
            println!("slot {number}: {}, {}", slot.x, slot.y);
        }
        assert_eq!((grid.columns, grid.slots.len()), (4, 20));
        let first = grid.slots[0];
        for (index, slot) in (0..).zip(&grid.slots) {
            let x = first.x + index % 4 * 96;
            let y = first.y + index / 4 * 96;
            assert!(slot.x.abs_diff(x) <= 1 && slot.y.abs_diff(y) <= 1);
        }
        assert!(first.x.abs_diff(73 + 44) <= 1, "{first:?}");
        assert_eq!(page(&image, Some(&grid), &[], false), Page::Known);
        let time = |what: &str, work: &dyn Fn()| {
            let mut times: Vec<_> = (0..20)
                .map(|_| {
                    let start = Instant::now();
                    work();
                    start.elapsed()
                })
                .collect();
            times.sort();
            println!("{what}: median {:?}, worst {:?}", times[10], times[19]);
        };
        time("search", &|| drop(find(&image, false)));
        time("known place", &|| assert!(grid.is_in(&image)));
    }
}

/// Run with `--release -- --ignored --nocapture`.
#[test]
#[ignore = "prints times"]
fn timing() {
    for (name, width, height) in SCREENS {
        let scene = Scene::new(width, height);
        let (closed, open) = (scene.draw(false), scene.draw(true));
        let known = Grid::from_slots(scene.middles()).unwrap();
        let time = |what: &str, work: &dyn Fn() -> bool| {
            let mut times: Vec<_> = (0..10)
                .map(|_| {
                    let start = Instant::now();
                    std::hint::black_box(work());
                    start.elapsed()
                })
                .collect();
            times.sort();
            println!(
                "{name}: {what}: median {:?}, worst {:?}",
                times[5], times[9]
            );
        };
        time("found", &|| find(&open, false).grid.is_some());
        time("not found", &|| find(&closed, false).grid.is_some());
        time("not found, all sizes", &|| {
            find(&closed, true).grid.is_some()
        });
        time("known place", &|| known.is_in(&open));
    }
}
