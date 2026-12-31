use std::time::Instant;

use super::*;
use crate::image::{Area, ImageArea};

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
    /// Brightness of the frames above what is behind them.
    frame: i32,
    noise: i32,
    /// Percent.
    brightness: i32,
    seed: u64,
    hover: Option<usize>,
    pitch: f64,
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
            at: (190.0, 480.0),
            columns: 2,
            slots: 12,
            covered: Vec::new(),
            frame: 40,
            noise: 2,
            brightness: 100,
            seed: 7,
            hover: None,
            pitch: PITCH,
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
                x: x.round() as i32,
                y: y.round() as i32,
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
        let (size, line) = (px(SLOT), px(2.5).max(1));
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
        for (index, middle) in self.middles().into_iter().enumerate() {
            if self.covered.contains(&index) {
                continue;
            }
            let x = middle.x - area.x - (size - 1) / 2;
            let y = middle.y - area.y - (size - 1) / 2;
            let hovered = self.hover == Some(index);
            let frame = self.frame + if hovered { 140 } else { 0 };
            canvas.fill([x, y, size, size], |old| old + frame);
            let inner = size - 2 * line;
            canvas.fill([x + line, y + line, inner, inner], |old| old - frame + 8);
            // An icon.
            let mut icon = Random(self.seed * 31 + index as u64 + 5);
            for _ in 0..5 {
                let (w, h) = (icon.below(size / 2) + 3, icon.below(size / 2) + 3);
                let x = x + size / 5 + icon.below(size / 4);
                let y = y + size / 5 + icon.below(size / 4);
                let level = 60 + icon.below(160);
                canvas.fill([x, y, w, h], |_| level);
            }
        }
    }

    fn find(&self) -> Option<Grid> {
        find(&self.draw(false), &self.draw(true))
    }

    /// Finds every slot within 2 pixels.
    fn check(&self, name: &str) {
        let grid = self.find().unwrap_or_else(|| panic!("{name}: no grid"));
        let truth = self.middles();
        assert_eq!(grid.slots.len(), truth.len(), "{name}");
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
        at: (190.0, if slots == 20 { 170.0 } else { 450.0 }),
        ..Scene::new(width, height)
    }
}

fn size_scene((_, width, height): (&str, i32, i32), size: f64) -> Scene {
    Scene {
        size,
        at: (190.0 / size.max(1.0), 230.0),
        slots: 10,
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
        seed,
        ..Scene::new(width, height)
    }
}

#[test]
fn finds_the_slots_on_every_screen() {
    for (screen, slots) in SCREENS.into_iter().zip([6, 12, 20].into_iter().cycle()) {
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
        for slots in [6, 9, 12, 15, 20] {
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
    for covered in [vec![4, 5], vec![7], vec![2, 3, 9]] {
        let scene = Scene {
            covered: covered.clone(),
            ..Scene::new(2560, 1440)
        };
        scene.check(&format!("without {covered:?}"));
    }
    // An odd number, so that the last row has one.
    let scene = Scene {
        slots: 11,
        ..Scene::new(1920, 1080)
    };
    scene.check("11 slots");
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
    // The page was open already.
    let open = page.draw(true);
    assert_eq!(find(&open, &open), None);
    for (columns, slots, name) in [(3, 18, "3 columns"), (1, 8, "1 column"), (2, 4, "2 rows")] {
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
        slots: 10,
        ..page.clone()
    };
    assert_eq!(wide.find(), None, "another pitch");
    // Pictures of different windows.
    let other = Scene::new(1920, 1080);
    assert_eq!(find(&other.draw(false), &page.draw(true)), None);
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
    }
}

#[test]
fn the_mark_is_on_the_title() {
    let scene = Scene::new(2560, 1440);
    let mark = scene.find().unwrap().mark.unwrap();
    let above = scene.middles()[0].y - 58 - mark.y;
    assert!((50..=84).contains(&above), "{above}");
    // Too dark to tell.
    let dark = Scene {
        brightness: 50,
        ..scene
    };
    assert_eq!(dark.find().unwrap().mark, None);
}

#[test]
fn sees_which_slot_lit_up() {
    for (width, height) in [(1920, 1080), (3840, 2160)] {
        let page = Scene::new(width, height);
        let look = |hover, noise| {
            let scene = Scene {
                hover,
                noise,
                ..page.clone()
            };
            scene.draw(true)
        };
        let calm = [look(None, 2), look(None, 3)];
        let grid = find(&page.draw(false), &calm[0]).unwrap();
        assert_eq!(lit(&calm, &look(Some(5), 4), &grid, 5), Lit::Own);
        assert_eq!(lit(&calm, &look(Some(5), 4), &grid, 3), Lit::Other(5));
        assert_eq!(lit(&calm, &look(None, 4), &grid, 5), Lit::Nothing);
        let other = Scene::new(1280, 720).draw(true);
        assert_eq!(lit(&calm, &other, &grid, 5), Lit::Nothing);
    }
}

/// Run with `--release -- --ignored --nocapture`.
#[test]
#[ignore = "prints times"]
fn timing() {
    for (name, width, height) in SCREENS {
        let scene = Scene::new(width, height);
        let (before, after) = (scene.draw(false), scene.draw(true));
        let mut times: Vec<_> = (0..10)
            .map(|_| {
                let start = Instant::now();
                assert!(find(&before, &after).is_some());
                start.elapsed()
            })
            .collect();
        times.sort();
        let grid = find(&before, &after).unwrap();
        let calm = [after.clone(), after.clone()];
        let start = Instant::now();
        let _ = lit(&calm, &after, &grid, 1);
        let hover = start.elapsed();
        println!("{name}: {:?} to {:?}, hover {hover:?}", times[0], times[9]);
    }
}
