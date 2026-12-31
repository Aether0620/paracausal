//! The matcher on made-up pictures. Nothing here reads the screen.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::*;

/// Repeatable random numbers.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % limit as u64).unwrap()
    }

    fn byte(&mut self) -> u8 {
        u8::try_from(self.next() % 256).unwrap()
    }
}

/// Side of the drawings the test icons are made from.
const DRAWING: usize = 384;

/// A drawing of coloured ellipses and boxes, different for each seed.
fn drawing(seed: u64) -> Arc<Vec<u8>> {
    static DRAWINGS: Mutex<BTreeMap<u64, Arc<Vec<u8>>>> = Mutex::new(BTreeMap::new());
    let mut drawings = DRAWINGS.lock().unwrap();
    let drawing = drawings.entry(seed).or_insert_with(|| Arc::new(draw(seed)));
    Arc::clone(drawing)
}

fn draw(seed: u64) -> Vec<u8> {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut pixels: Vec<[u8; 3]> = vec![[random.byte() / 2; 3]; DRAWING * DRAWING];
    for shape in 0..14 {
        let color = [random.byte(), random.byte(), random.byte()];
        let (cx, cy) = (random.below(DRAWING), random.below(DRAWING));
        let (rx, ry) = (20 + random.below(90), 20 + random.below(90));
        for (index, pixel) in pixels.iter_mut().enumerate() {
            let dx = (index % DRAWING).abs_diff(cx) as f64 / rx as f64;
            let dy = (index / DRAWING).abs_diff(cy) as f64 / ry as f64;
            let inside = if shape % 2 == 0 {
                dx * dx + dy * dy < 1.0
            } else {
                dx.max(dy) < 0.8
            };
            if inside {
                *pixel = color;
            }
        }
    }
    pixels.concat()
}

fn icon(seed: u64) -> GunIcon {
    GunIcon::new(DRAWING, DRAWING, &drawing(seed)).unwrap()
}

const DUALITY: u64 = 11;
const LORENTZ: u64 = 22;

fn game(width: i32, height: i32) -> Area {
    Area {
        x: -100,
        y: 50,
        width,
        height,
    }
}

struct Scene {
    part: ImageArea,
    area: Area,
    game: Area,
    rgb: Vec<u8>,
}

impl Scene {
    /// A dark background with a slow colour change.
    fn new(part: ImageArea, game: Area) -> Self {
        let area = part.area(game).unwrap();
        let mut rgb = Vec::new();
        for y in 0..area.height {
            for x in 0..area.width {
                let value = |v: i32| u8::try_from(v.rem_euclid(256)).unwrap();
                rgb.extend([
                    value(30 + x * 20 / area.width),
                    value(35 + y * 25 / area.height),
                    value(45),
                ]);
            }
        }
        Self {
            part,
            area,
            game,
            rgb,
        }
    }

    /// Draws an icon as the game would, at a reference position.
    fn draw(mut self, seed: u64, x: f64, y: f64) -> Self {
        let scale = Scale::of(self.game).unwrap();
        let (left, top) = scale.place(x, y);
        let (left, top) = (
            (left - f64::from(self.area.x)).round() as i32,
            (top - f64::from(self.area.y)).round() as i32,
        );
        let size = (128.0 * scale.factor).round() as usize;
        let step = DRAWING as f64 / size as f64;
        let small = Picture::shrink(&drawing(seed), DRAWING, (step, step), (size, size));
        let [red, green, blue] = &small.channels;
        for (index, ((r, g), b)) in red.iter().zip(green).zip(blue).enumerate() {
            let x = left + i32::try_from(index % size).unwrap();
            let y = top + i32::try_from(index / size).unwrap();
            self.set(x, y, [r, g, b].map(|value| value.round() as u8));
        }
        self
    }

    fn set(&mut self, x: i32, y: i32, pixel: [u8; 3]) {
        if (0..self.area.width).contains(&x) && (0..self.area.height).contains(&y) {
            let at = usize::try_from((y * self.area.width + x) * 3).unwrap();
            self.rgb[at..at + 3].copy_from_slice(&pixel);
        }
    }

    /// Paints a dark box over it, in reference pixels.
    fn cover(self, place: [f64; 4]) -> Self {
        self.paint(place, [18, 20, 24])
    }

    fn paint(mut self, [left, top, right, bottom]: [f64; 4], color: [u8; 3]) -> Self {
        let scale = Scale::of(self.game).unwrap();
        let ((left, top), (right, bottom)) = (scale.place(left, top), scale.place(right, bottom));
        for y in top as i32..bottom as i32 {
            for x in left as i32..right as i32 {
                self.set(x - self.area.x, y - self.area.y, color);
            }
        }
        self
    }

    fn noise(mut self, strength: i32) -> Self {
        let mut random = Random(77);
        for value in &mut self.rgb {
            let change = i32::from(random.byte()) * 2 * strength / 255 - strength;
            *value = u8::try_from((i32::from(*value) + change).clamp(0, 255)).unwrap();
        }
        self
    }

    fn search(&self) -> GunSearch {
        let image = ScreenImage::new(self.area, self.game, self.rgb.clone()).unwrap();
        GunSearch {
            image: Arc::new(image),
            part: self.part,
            icons: Arc::new([vec![icon(DUALITY)], vec![icon(LORENTZ)]]),
            looks: [None, None],
            only: None,
            near: None,
            only_near: false,
            covered: false,
        }
    }

    fn run(&self) -> GunsSeen {
        self.search().run()
    }

    fn covered(&self) -> GunsSeen {
        GunSearch {
            covered: true,
            ..self.search()
        }
        .run()
    }

    /// Whether the place is right, to within one fine pixel.
    fn is_at(&self, seen: GunSeen, x: f64, y: f64) -> bool {
        let scale = Scale::of(self.game).unwrap();
        let (x, y) = scale.place(x + 64.0, y + 64.0);
        let limit = (FINE * scale.factor + 1.5).ceil();
        seen.area.is_some_and(|area| {
            let center = area.center();
            (f64::from(center.x) - x).abs() <= limit && (f64::from(center.y) - y).abs() <= limit
        })
    }
}

const SCREENS: [(i32, i32); 6] = [
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    (1366, 768),
    (3440, 1440),
    (1920, 1200),
];

#[test]
fn finds_both_guns_on_every_screen() {
    for (width, height) in SCREENS {
        let game = game(width, height);
        let slot = Scene::new(ImageArea::EnergySlot, game).draw(DUALITY, 628.0, 628.0);
        let seen = slot.run();
        assert!(slot.is_at(seen.duality, 628.0, 628.0), "{width}: {seen:?}");
        assert!(seen.duality.score > 860, "{width}: {seen:?}");
        assert_eq!(seen.lorentz.area, None, "{width}: {seen:?}");
        assert!(!seen.covered);

        let guns = Scene::new(ImageArea::EnergyGuns, game)
            .draw(3, 485.0, 628.0)
            .draw(4, 350.0, 628.0)
            .draw(LORENTZ, 215.0, 763.5)
            .draw(DUALITY, 628.0, 628.0);
        let seen = guns.run();
        assert!(guns.is_at(seen.lorentz, 215.0, 763.5), "{width}: {seen:?}");
        assert!(guns.is_at(seen.duality, 628.0, 628.0), "{width}: {seen:?}");
    }
}

#[test]
fn finds_a_gun_wherever_it_is() {
    // Every offset within one coarse pixel, so between the pixels it looks at.
    for offset in 0..8 {
        let (x, y) = (300.0 + f64::from(offset), 700.0 + f64::from(offset * 3 % 8));
        let guns = Scene::new(ImageArea::EnergyGuns, game(1920, 1080)).draw(LORENTZ, x, y);
        let seen = guns.run();
        assert!(guns.is_at(seen.lorentz, x, y), "{offset}: {seen:?}");
        assert_eq!(seen.duality.area, None);
    }
}

#[test]
fn other_guns_noise_and_flat_pictures_are_not_matches() {
    let empty = Scene::new(ImageArea::EnergyGuns, game(1920, 1080));
    let mut others = Scene::new(ImageArea::EnergyGuns, game(1920, 1080));
    for (seed, place) in (100..).zip(0..9) {
        others = others.draw(seed, PLACES_X[place % 3], PLACES_Y[place / 3]);
    }
    let noise = Scene::new(ImageArea::EnergyGuns, game(1920, 1080)).noise(127);
    let mut flat = Scene::new(ImageArea::EnergyGuns, game(1920, 1080));
    flat.rgb.fill(0);
    for scene in [empty, others, noise, flat] {
        let seen = scene.covered();
        assert_eq!(
            (seen.duality.area, seen.lorentz.area),
            (None, None),
            "{seen:?}"
        );
        assert!(
            seen.duality.score < 650 && seen.lorentz.score < 650,
            "{seen:?}"
        );
    }
}

#[test]
fn noise_and_brightness_on_a_gun_do_not_hide_it() {
    let scene = || Scene::new(ImageArea::EnergySlot, game(1920, 1080)).draw(LORENTZ, 628.0, 628.0);
    let mut dark = scene();
    for value in &mut dark.rgb {
        *value = *value / 2 + 10;
    }
    for scene in [scene().noise(40), dark] {
        let seen = scene.run();
        assert!(scene.is_at(seen.lorentz, 628.0, 628.0), "{seen:?}");
        assert_eq!(seen.duality.area, None);
    }
}

#[test]
fn a_partly_covered_gun_is_found_by_what_is_visible() {
    let mut by_parts = 0;
    let duality = (DUALITY, 485.0, 628.0);
    let lorentz = (LORENTZ, 350.0, 763.5);
    for (width, height, guns) in [
        (1920, 1080, vec![duality, lorentz]),
        (3840, 2160, vec![lorentz]),
    ] {
        for (seed, x, y) in guns {
            // Half of it.
            for cover in [
                [x + 64.0, y - 20.0, x + 200.0, y + 200.0],
                [x - 20.0, y + 64.0, x + 200.0, y + 200.0],
                [x - 20.0, y - 20.0, x + 200.0, y + 64.0],
            ] {
                let scene = Scene::new(ImageArea::EnergyGuns, game(width, height))
                    .draw(3, 215.0, 899.0)
                    .draw(seed, x, y)
                    .cover(cover);

                let seen = scene.covered();
                let (right, wrong) = if seed == DUALITY {
                    (seen.duality, seen.lorentz)
                } else {
                    (seen.lorentz, seen.duality)
                };
                by_parts += u32::from(seen.covered);
                assert!(scene.is_at(right, x, y), "{seen:?}");
                assert_eq!(wrong.area, None, "{seen:?}");
            }
            // All of it.
            let scene = Scene::new(ImageArea::EnergyGuns, game(width, height))
                .draw(seed, x, y)
                .cover([x, y, x + 129.0, y + 129.0]);
            let seen = scene.covered();
            assert_eq!((seen.duality.area, seen.lorentz.area), (None, None));
        }
    }
    // Some halves are enough for the whole icon to match.
    assert!(by_parts >= 5, "{by_parts} of 9");
}

#[test]
fn a_search_can_be_limited() {
    let game = game(1920, 1080);
    let guns = Scene::new(ImageArea::EnergyGuns, game)
        .draw(LORENTZ, 485.0, 628.0)
        .draw(DUALITY, 350.0, 628.0);
    let at = guns.run();
    let only = |only, near| {
        let search = guns.search();
        GunSearch {
            only: Some(only),
            near,
            only_near: near.is_some(),
            covered: true,
            ..search
        }
        .run()
    };
    assert_eq!(only(Gun::Duality, None).duality, at.duality);
    assert_eq!(only(Gun::Duality, None).lorentz, GunSeen::default());
    assert_eq!(only(Gun::Duality, at.duality.area).duality, at.duality);
    // Duality is not where Lorentz Driver is.
    assert_eq!(only(Gun::Duality, at.lorentz.area).duality.area, None);
    // A wrong idea of where it is does no harm.
    let search = GunSearch {
        near: at.lorentz.area,
        only: Some(Gun::Duality),
        ..guns.search()
    };
    assert_eq!(search.run().duality, at.duality);
}

#[test]
fn icons_are_checked_and_kept_as_they_are() {
    let icon = icon(DUALITY);
    assert_eq!(icon.rgb().len(), 96 * 96 * 3);
    assert_eq!(GunIcon::new(96, 96, icon.rgb()), Ok(icon.clone()));
    assert_eq!(
        GunIcon::new(96, 95, icon.rgb()),
        Err(IconError::WrongLength)
    );
    assert_eq!(
        GunIcon::new(usize::MAX, 9, &[]),
        Err(IconError::WrongLength)
    );
    assert_eq!(
        GunIcon::new(31, 31, &[0; 31 * 31 * 3]),
        Err(IconError::TooSmall)
    );
    assert_eq!(
        GunIcon::new(96, 96, &[200; 96 * 96 * 3]),
        Err(IconError::NoDetail)
    );
}

#[test]
fn an_icon_copied_from_the_slot_matches() {
    for (width, height) in SCREENS {
        let game = game(width, height);
        let slot = Scene::new(ImageArea::EnergyIcon, game).draw(DUALITY, 628.0, 628.0);
        let size = |v: i32| usize::try_from(v).unwrap();
        let own = GunIcon::new(size(slot.area.width), size(slot.area.height), &slot.rgb).unwrap();
        let guns = Scene::new(ImageArea::EnergyGuns, game).draw(DUALITY, 350.0, 899.0);
        let search = GunSearch {
            icons: Arc::new([vec![own], vec![icon(LORENTZ)]]),
            ..guns.search()
        };
        let seen = search.run();
        assert!(guns.is_at(seen.duality, 350.0, 899.0), "{width}: {seen:?}");
        assert!(seen.duality.score > 860, "{width}: {seen:?}");
    }
}

#[test]
fn tiny_windows_are_safe() {
    for (width, height) in [(1, 1), (40, 30), (200, 5000), (5000, 60)] {
        let game = game(width, height);
        for part in [ImageArea::EnergySlot, ImageArea::EnergyGuns] {
            if part.area(game).is_some() {
                Scene::new(part, game).covered();
            }
        }
    }
    assert_eq!(ImageArea::EnergySlot.area(game(0, 10)), None);
}

/// Run with `cargo test --release -p limiter-macros -- --ignored --nocapture`.
#[test]
#[ignore = "measures time"]
fn how_long_the_largest_search_takes() {
    for (width, height) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
        // No gun anywhere, so that every size is tried.
        let mut scene = Scene::new(ImageArea::EnergyGuns, game(width, height));
        for (seed, place) in (100..).zip(0..9) {
            scene = scene.draw(seed, PLACES_X[place % 3], PLACES_Y[place / 3]);
        }
        let found = Scene::new(ImageArea::EnergyGuns, game(width, height));
        let found = found.draw(LORENTZ, 215.0, 899.0);
        let time = |name: &str, search: GunSearch| {
            let mut times: Vec<_> = (0..15)
                .map(|_| {
                    let start = std::time::Instant::now();
                    std::hint::black_box(search.run());
                    start.elapsed()
                })
                .collect();
            times.sort();
            println!(
                "{width}x{height} {name}: median {:?}, worst {:?}",
                times[7], times[14]
            );
        };
        let one = |scene: &Scene, covered| GunSearch {
            only: Some(Gun::Lorentz),
            covered,
            ..scene.search()
        };
        time("one gun, found", one(&found, false));
        time("one gun, not found", one(&scene, false));
        time("one gun, not found, covered as well", one(&scene, true));
    }
}

#[test]
fn the_best_look_counts() {
    let looks = || Arc::new([vec![icon(31), icon(DUALITY), icon(32)], vec![icon(LORENTZ)]]);
    let slot = Scene::new(ImageArea::EnergySlot, game(1920, 1080)).draw(DUALITY, 628.0, 628.0);
    let search = GunSearch {
        icons: looks(),
        ..slot.search()
    };
    let seen = search.run();
    assert!(slot.is_at(seen.duality, 628.0, 628.0), "{seen:?}");
    assert_eq!((seen.duality.look, seen.lorentz.area), (1, None));
    // Only the look that was asked for.
    for (look, found) in [(1, true), (2, false)] {
        let search = GunSearch {
            looks: [Some(look), None],
            ..search.clone()
        };
        assert_eq!(search.run().duality.area.is_some(), found);
    }
    let none = GunSearch {
        icons: Arc::new([Vec::new(), Vec::new()]),
        covered: true,
        ..search
    };
    assert_eq!(none.run().duality, GunSeen::default());
}

/// What the game draws over an icon: a border, a season mark, diamonds, a symbol, and
/// another frame with the pointer when the mouse is on it.
#[test]
fn what_the_game_draws_over_it_does_not_matter() {
    for (width, height) in [(1920, 1080), (2560, 1440)] {
        for hovered in [false, true] {
            let (x, y) = (628.0, 628.0);
            let mut scene = Scene::new(ImageArea::EnergySlot, game(width, height));
            scene = scene.draw(DUALITY, x, y);
            let gold = [212, 180, 70];
            let light = [235, 235, 235];
            let mut boxes = vec![
                ([0.0, 0.0, 128.0, 6.0], gold),
                ([0.0, 122.0, 128.0, 128.0], gold),
                ([0.0, 0.0, 6.0, 128.0], gold),
                ([122.0, 0.0, 128.0, 128.0], gold),
                ([6.0, 6.0, 38.0, 38.0], [20, 20, 24]),
                ([14.0, 12.0, 30.0, 30.0], light),
                ([84.0, 96.0, 116.0, 118.0], [70, 220, 120]),
            ];
            for row in 0..5 {
                let top = 44.0 + 16.0 * f64::from(row);
                boxes.push(([12.0, top, 24.0, top + 12.0], gold));
            }
            if hovered {
                boxes.push(([-6.0, -6.0, 134.0, -4.0], light));
                boxes.push(([-6.0, 132.0, 134.0, 134.0], light));
                boxes.push(([-6.0, -6.0, -4.0, 134.0], light));
                boxes.push(([132.0, -6.0, 134.0, 134.0], light));
                boxes.push(([108.0, 80.0, 140.0, 112.0], light));
            }
            for ([left, top, right, bottom], color) in boxes {
                scene = scene.paint([x + left, y + top, x + right, y + bottom], color);
            }
            let seen = scene.run();
            assert!(
                scene.is_at(seen.duality, x, y),
                "{width}, {hovered}: {seen:?}"
            );
            assert!(seen.duality.score > 750, "{width}, {hovered}: {seen:?}");
            assert_eq!(seen.lorentz.area, None, "{width}, {hovered}: {seen:?}");
        }
    }
}

/// Reads a plain BMP file with 24 bits per pixel.
fn read_bmp(path: &std::path::Path) -> (usize, usize, Vec<u8>) {
    let file = std::fs::read(path).unwrap();
    let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let number = |at: usize| usize::try_from(number(at)).unwrap();
    assert!(&file[..2] == b"BM" && file[28] == 24);
    let (start, width, height) = (number(10), number(18), number(22));
    let line = (width * 3).div_ceil(4) * 4;
    let rows = (0..height)
        .rev()
        .map(|y| &file[start + y * line..][..width * 3]);
    let pixels = rows.flat_map(|row| row.as_chunks::<3>().0);
    let rgb = pixels.flat_map(|[b, g, r]| [*r, *g, *b]).collect();
    (width, height, rgb)
}

/// Compares the official icons with a real picture of the energy weapons, a piece of
/// a 1920x1080 screen. `GUNS_BMP` is the folder with it, `energy-expanded.bmp`, and
/// with the icons in `guns`, whose names begin with `duality-`, `lorentz-` or
/// `other-`. Without it this does nothing. Never add these to the repository.
#[test]
fn real_guns() {
    let Some(folder) = std::env::var_os("GUNS_BMP") else {
        return;
    };
    let folder = std::path::Path::new(&folder);
    let mut looks: BTreeMap<String, Vec<(String, GunIcon)>> = BTreeMap::new();
    let mut files: Vec<_> = std::fs::read_dir(folder.join("guns"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        let name = file.file_stem().unwrap().to_str().unwrap().to_owned();
        let (width, height, rgb) = read_bmp(&file);
        let gun = name.split('-').next().unwrap().to_owned();
        if let Ok(icon) = GunIcon::new(width, height, &rgb) {
            looks.entry(gun).or_default().push((name, icon));
        }
    }
    let icons =
        |gun: &str| -> Vec<GunIcon> { looks[gun].iter().map(|(_, icon)| icon.clone()).collect() };
    let icons = Arc::new([icons("duality"), icons("lorentz")]);
    let (width, height, rgb) = read_bmp(&folder.join("energy-expanded.bmp"));
    let game = Area {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let side = |pixels: usize| i32::try_from(pixels).unwrap();
    let area = Area {
        // The equipped gun is at (437, 265) in it.
        x: 471 - 437,
        y: 471 - 265,
        width: side(width),
        height: side(height),
    };
    let image = Arc::new(ScreenImage::new(area, game, rgb).unwrap());
    let place = |(x, y): (i32, i32)| Area {
        x: x + area.x,
        y: y + area.y,
        width: 96,
        height: 96,
    };
    let search = GunSearch {
        image,
        part: ImageArea::EnergyGuns,
        icons,
        looks: [None, None],
        only: None,
        near: None,
        only_near: false,
        covered: false,
    };
    // Everywhere.
    let seen = search.run();
    println!("whole picture: {seen:?}");
    for (gun, at) in [(seen.duality, (326, 367)), (seen.lorentz, (224, 367))] {
        let (found, real) = (gun.area.unwrap().center(), place(at).center());
        let off = found.x.abs_diff(real.x).max(found.y.abs_diff(real.y));
        assert!(off <= 3 && gun.score >= 850, "{gun:?} is not at {real:?}");
    }
    // Each place by itself, also for a gun that is partly covered.
    let places = [
        ("row 1, column 1", (122, 265)),
        ("row 1, column 2", (224, 265)),
        ("row 1, column 3", (326, 265)),
        ("row 2, column 1", (122, 367)),
        ("Lorentz Driver", (224, 367)),
        ("Duality", (326, 367)),
        ("row 3, column 1", (122, 469)),
        ("row 3, column 2", (224, 469)),
        ("row 3, column 3", (326, 469)),
        ("Ergo Sum, equipped", (437, 265)),
        ("kinetic", (437, 139)),
        ("power", (437, 391)),
        ("ghost", (437, 517)),
    ];
    for covered in [false, true] {
        for (name, at) in places {
            let one = GunSearch {
                near: Some(place(at)),
                only_near: true,
                covered,
                ..search.clone()
            };
            let seen = one.run();
            let (duality, lorentz) = (seen.duality, seen.lorentz);
            println!(
                "covered {covered}, {name}: Duality {}, Lorentz Driver {}",
                duality.score, lorentz.score
            );
            assert_eq!(duality.area.is_some(), name == "Duality", "{seen:?}");
            assert_eq!(lorentz.area.is_some(), name == "Lorentz Driver", "{seen:?}");
        }
    }
    // Without the two guns' own looks, every other exotic icon.
    let others = &looks["other"];
    let mut best = Vec::new();
    for (name, icon) in others {
        for at in [(326, 367), (224, 367)] {
            let one = GunSearch {
                icons: Arc::new([vec![icon.clone()], Vec::new()]),
                near: Some(place(at)),
                only_near: true,
                ..search.clone()
            };
            best.push((one.run().duality.score, name, at));
        }
    }
    best.sort();
    println!("other icons at the two guns: {:?}", &best[best.len() - 4..]);
    assert!(best.last().unwrap().0 < 600);
    // The pointer, or a tooltip over 40 % of it.
    for (name, at, duality) in [
        ("Lorentz Driver", (224, 367), false),
        ("Duality", (326, 367), true),
    ] {
        for [left, top, right, bottom] in [[60, 60, 90, 96], [58, 0, 96, 96], [0, 58, 96, 96]] {
            let mut rgb = search.image.rgb().to_vec();
            for y in at.1 + top..at.1 + bottom {
                for x in at.0 + left..at.0 + right {
                    let here = usize::try_from((y * area.width + x) * 3).unwrap();
                    rgb[here..here + 3].fill(if right == 90 { 230 } else { 18 });
                }
            }
            let one = GunSearch {
                image: Arc::new(ScreenImage::new(area, game, rgb).unwrap()),
                near: Some(place(at)),
                only_near: true,
                covered: true,
                ..search.clone()
            };
            let seen = one.run();
            println!("{name} without {left}, {top}: {seen:?}");
            assert_eq!(seen.duality.area.is_some(), duality);
            assert_eq!(seen.lorentz.area.is_some(), !duality);
        }
    }
    // Any other exotic gun in the slot, also by its visible parts.
    let mut best = Vec::new();
    for (name, icon) in others {
        let mut rgb = search.image.rgb().to_vec();
        for (y, row) in (265..).zip(icon.rgb().as_chunks::<{ 96 * 3 }>().0) {
            let from = (y * width + 437) * 3;
            rgb[from..from + row.len()].copy_from_slice(row);
        }
        let one = GunSearch {
            image: Arc::new(ScreenImage::new(area, game, rgb).unwrap()),
            near: Some(place((437, 265))),
            only_near: true,
            ..search.clone()
        };
        let whole = one.run();
        let parts = GunSearch {
            covered: true,
            ..one
        }
        .run();
        for (covered, seen) in [(false, whole), (true, parts)] {
            best.push((covered, seen.duality.score, "Duality", name));
            best.push((covered, seen.lorentz.score, "Lorentz Driver", name));
            let found = seen.duality.area.or(seen.lorentz.area);
            assert_eq!(found, None, "{name}, covered {covered}: {seen:?}");
        }
    }
    best.sort();
    let whole = best.iter().filter(|b| !b.0).count();
    println!("others in the slot: {:?}", &best[whole - 4..whole]);
    println!("by parts: {:?}", &best[best.len() - 4..]);
    let time = |what: &str, search: &GunSearch| {
        let mut times: Vec<_> = (0..15)
            .map(|_| {
                let start = std::time::Instant::now();
                std::hint::black_box(search.run());
                start.elapsed()
            })
            .collect();
        times.sort();
        println!("{what}: median {:?}, worst {:?}", times[7], times[14]);
    };
    time("both guns, all looks", &search);
    let known = GunSearch {
        looks: [Some(seen.duality.look), Some(seen.lorentz.look)],
        ..search
    };
    time("both guns, known looks", &known);
}
