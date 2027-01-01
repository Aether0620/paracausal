//! Finds Duality and Lorentz Driver in a picture of the inventory.
//!
//! The picture is shrunk to one pixel per 4 reference pixels ("fine"), and once
//! more to half of that ("coarse"). There are two ways to compare:
//!
//! - **Whole icon**: the icon slides over the coarse picture in several sizes, by
//!   its colours. The best places are compared again on the fine one, by the
//!   strength and direction of their edges: exotic guns share a background, but
//!   not a shape. What the game draws over the icon does not count: the border, the
//!   season mark, the diamonds on the left and the symbol at the lower right.
//! - **Covered icon**: only near the fixed places of the menu, but the icon is
//!   cut into 7x7 cells and only the best cells count. For when the mouse or a
//!   tooltip hides a part.
//!
//! Both use normalised cross-correlation, so brightness and contrast do not matter.
//!
//! Each gun has a list of looks (ornaments). The best one counts.

use std::ops::Range;
use std::sync::Arc;

use crate::image::{Area, ImageArea, Scale, ScreenImage};

/// Width and height of a stored icon.
const ICON: usize = 96;
/// Reference pixels per fine pixel.
const FINE: f64 = 4.0;
/// Icon sizes in coarse pixels, most likely first: an icon is 128 reference
/// pixels wide, which makes 16.
const SIZES: [usize; 9] = [16, 15, 17, 14, 13, 12, 11, 10, 18];
/// Icon sizes in fine pixels for a covered icon.
const COVERED_SIZES: [usize; 3] = [32, 31, 33];
/// Cells per side.
const CELLS: usize = 7;
/// The part of the icon that has to be visible, by weight.
const VISIBLE: f32 = 0.4;

// The thresholds, all in one place. Measured on a real picture of 1920x1080 with the
// official icons: the right gun has 0.91 and 0.95, any other gun in it at most 0.49,
// and any of 143 other exotic icons at most 0.61. By its visible parts the right gun
// has 0.87 or more, any other gun in it at most 0.63, and any other icon at most 0.74.
/// A whole icon counts from this similarity.
pub(crate) const WHOLE_MIN: f32 = 0.70;
/// Above this no other size or look is tried.
const WHOLE_SURE: f32 = 0.86;
/// A covered icon counts from this similarity,
const COVERED_MIN: f32 = 0.80;
/// if it is this much better than the other gun.
const COVERED_LEAD: f32 = 0.08;
/// Less variation than this is one flat colour,
const FLAT: f32 = 25.0;
/// and less than this has no edges.
const NO_EDGES: f32 = 6.0;

/// Places worth a second look, per size.
const PEAKS: usize = 4;
/// Two peaks are at least this far apart, in coarse pixels.
const PEAK_GAP: usize = 4;

/// Top left corners of the nine places beside the slot, in reference pixels.
const PLACES_X: [f64; 3] = [480.0, 344.0, 208.0];
const PLACES_Y: [f64; 3] = [628.0, 764.0, 900.0];
/// The same for the slot itself.
const SLOT: (f64, f64) = (628.0, 628.0);

/// Why a picture cannot be used as a gun icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconError {
    /// The number of bytes does not fit the size.
    WrongLength,
    /// Smaller than 32x32.
    TooSmall,
    /// Nearly one colour, so it would match anything or nothing.
    NoDetail,
}

impl std::fmt::Display for IconError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            IconError::WrongLength => "The gun picture is damaged.",
            IconError::TooSmall => "The gun picture is too small.",
            IconError::NoDetail => "The gun picture shows nothing but one colour.",
        })
    }
}

impl std::error::Error for IconError {}

/// A picture of a gun's inventory icon: 96x96 pixels.
#[derive(Clone, PartialEq, Eq)]
pub struct GunIcon {
    rgb: Arc<[u8]>,
}

impl GunIcon {
    /// Takes a square picture of any size from 32x32 and brings it to 96x96. It
    /// must show the icon from edge to edge, as [`ImageArea::EnergyIcon`] does.
    /// `rgb` is laid out as in [`ScreenImage::new`].
    pub fn new(width: usize, height: usize, rgb: &[u8]) -> Result<Self, IconError> {
        let length = width.checked_mul(height).and_then(|n| n.checked_mul(3));
        if length != Some(rgb.len()) {
            return Err(IconError::WrongLength);
        }
        if width.min(height) < 32 {
            return Err(IconError::TooSmall);
        }
        let step = (width as f64 / ICON as f64, height as f64 / ICON as f64);
        let picture = Picture::shrink(rgb, width, step, (ICON, ICON));
        if Template::new(&picture, 32, false).is_none() {
            return Err(IconError::NoDetail);
        }
        let [red, green, blue] = &picture.channels;
        let pixels = red.iter().zip(green).zip(blue);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let bytes = pixels.flat_map(|((r, g), b)| [r, g, b].map(|v| v.round() as u8));
        Ok(Self {
            rgb: bytes.collect(),
        })
    }

    /// The 96x96 pixels, to be saved. [`GunIcon::new`] takes them back unchanged.
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    fn picture(&self) -> Picture {
        Picture::shrink(&self.rgb, ICON, (1.0, 1.0), (ICON, ICON))
    }
}

impl std::fmt::Debug for GunIcon {
    /// Without the pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GunIcon")
    }
}

/// The two guns of 75 Damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gun {
    Duality,
    Lorentz,
}

impl Gun {
    pub fn other(self) -> Gun {
        match self {
            Gun::Duality => Gun::Lorentz,
            Gun::Lorentz => Gun::Duality,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Gun::Duality => "Duality",
            Gun::Lorentz => "Lorentz Driver",
        }
    }
}

/// One search for both guns in one picture. Made by [`Damage75`]; the app only
/// runs it.
///
/// [`Damage75`]: crate::Damage75
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GunSearch {
    pub(crate) image: Arc<ScreenImage>,
    /// What the picture shows.
    pub(crate) part: ImageArea,
    /// The looks of Duality and of Lorentz Driver.
    pub(crate) icons: Arc<[Vec<GunIcon>; 2]>,
    /// Only try this look of each.
    pub(crate) looks: [Option<usize>; 2],
    /// Only look for this one.
    pub(crate) only: Option<Gun>,
    /// Look here first.
    pub(crate) near: Option<Area>,
    /// And nowhere else.
    pub(crate) only_near: bool,
    /// Also look for a covered icon if there is no whole one.
    pub(crate) covered: bool,
}

impl GunSearch {
    /// Does the work. Pure calculation.
    pub fn run(&self) -> GunsSeen {
        self.search().unwrap_or_default()
    }

    /// `None` if the picture is too small to show anything.
    fn search(&self) -> Option<GunsSeen> {
        let area = self.image.area();
        let factor = Scale::of(self.image.game())?.factor;
        let step = FINE * factor;
        // Screen pixels per fine pixel, and fine pixels in the picture.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = |pixels: i32| (f64::from(pixels) / step + 1e-6) as usize;
        let size = (size(area.width), size(area.height));
        let width = usize::try_from(area.width).ok()?;
        let fine = Picture::shrink(self.image.rgb(), width, (step, step), size);
        let coarse = fine.half();
        let pictures = Pictures {
            edges: Sums::new(fine.edges()),
            fine,
            coarse: Sums::new(coarse),
        };

        let icons = [0, 1].map(|gun: usize| -> Vec<(usize, Picture)> {
            let looks = self.icons[gun].iter().enumerate();
            let looks = looks.filter(|(look, _)| self.looks[gun].is_none_or(|l| l == *look));
            looks.map(|(look, icon)| (look, icon.picture())).collect()
        });
        let view = View { area, step };
        let mut seen = GunsSeen::default();
        for (looks, (gun, seen)) in icons.iter().zip([
            (Gun::Duality, &mut seen.duality),
            (Gun::Lorentz, &mut seen.lorentz),
        ]) {
            if self.only.is_some_and(|only| only != gun) {
                continue;
            }
            let near = self.near.map(|near| view.near(near));
            let mut best = None;
            if near.is_some() {
                best = best_look(looks, |icon| whole(icon, &pictures, near.clone()));
            }
            if !self.only_near && best.is_none_or(|(_, hit)| hit.score < WHOLE_MIN) {
                best = best_look(looks, |icon| whole(icon, &pictures, None)).or(best);
            }
            *seen = view.seen(best, WHOLE_MIN);
        }
        if self.covered && seen.duality.area.is_none() && seen.lorentz.area.is_none() {
            let places = self.places(&view);
            let hits = [0, 1].map(|gun: usize| {
                best_look(&icons[gun], |icon| covered(icon, &pictures.fine, &places))
            });
            let score = hits.map(|hit| hit.map_or(0.0, |(_, hit)| hit.score));
            let min = |other: usize| COVERED_MIN.max(score[other] + COVERED_LEAD);
            seen = GunsSeen {
                duality: view.seen(hits[0], min(1)),
                lorentz: view.seen(hits[1], min(0)),
                covered: true,
            };
        }
        Some(seen)
    }

    /// Top left corners where an icon can be, in fine pixels.
    fn places(&self, view: &View) -> Vec<(i32, i32)> {
        if self.only_near {
            let place = |near: Area| view.position(f64::from(near.x), f64::from(near.y));
            return self.near.map(place).into_iter().collect();
        }
        let Some(scale) = Scale::of(self.image.game()) else {
            return Vec::new();
        };
        let place = |(x, y)| {
            let (x, y) = scale.place(x, y);
            view.position(x, y)
        };
        if self.part == ImageArea::EnergyGuns {
            let all = PLACES_Y.iter().flat_map(|y| PLACES_X.map(|x| (x, *y)));
            all.map(place).collect()
        } else {
            vec![place(SLOT)]
        }
    }
}

/// The part of the screen in the ways it is compared.
struct Pictures {
    fine: Picture,
    /// The edges in `fine`.
    edges: Sums,
    coarse: Sums,
}

/// The look with the best similarity. Stops at one that is sure.
fn best_look(
    looks: &[(usize, Picture)],
    find: impl Fn(&Picture) -> Option<Hit>,
) -> Option<(usize, Hit)> {
    let mut best: Option<(usize, Hit)> = None;
    for (look, icon) in looks {
        let Some(hit) = find(icon) else { continue };
        if best.is_none_or(|(_, best)| hit.score > best.score) {
            best = Some((*look, hit));
        }
        if hit.score > WHOLE_SURE {
            break;
        }
    }
    best
}

/// Where the fine picture is on the screen.
struct View {
    area: Area,
    /// Screen pixels per fine pixel.
    step: f64,
}

#[allow(clippy::cast_possible_truncation)]
impl View {
    fn position(&self, x: f64, y: f64) -> (i32, i32) {
        (
            ((x - f64::from(self.area.x)) / self.step).round() as i32,
            ((y - f64::from(self.area.y)) / self.step).round() as i32,
        )
    }

    /// Coarse positions around a place on the screen.
    fn near(&self, place: Area) -> (Range<usize>, Range<usize>) {
        let (x, y) = self.position(f64::from(place.x), f64::from(place.y));
        let around = |at: i32| {
            let edge = |value: i32| usize::try_from(value).unwrap_or(0);
            edge(at / 2 - 3)..edge(at / 2 + 4)
        };
        (around(x), around(y))
    }

    fn seen(&self, hit: Option<(usize, Hit)>, min: f32) -> GunSeen {
        let Some((look, hit)) = hit else {
            return GunSeen::default();
        };
        let pixels = |fine: usize| (fine as f64 * self.step).round() as i32;
        GunSeen {
            score: (hit.score * 1000.0) as i32,
            look,
            area: (hit.score >= min).then(|| Area {
                x: self.area.x + pixels(hit.x),
                y: self.area.y + pixels(hit.y),
                width: pixels(hit.size),
                height: pixels(hit.size),
            }),
        }
    }
}

/// A similarity at a place, in pixels of the picture that was searched.
#[derive(Debug, Clone, Copy)]
struct Hit {
    score: f32,
    x: usize,
    y: usize,
    size: usize,
}

/// Slides the whole icon over the picture. `near` limits the coarse positions.
fn whole(
    icon: &Picture,
    pictures: &Pictures,
    near: Option<(Range<usize>, Range<usize>)>,
) -> Option<Hit> {
    let Pictures { edges, coarse, .. } = pictures;
    let mut best: Option<Hit> = None;
    for size in SIZES {
        let Some(template) = Template::new(icon, size, false) else {
            continue;
        };
        let mut peaks: Vec<Hit> = Vec::new();
        let (columns, rows) = coarse.positions(size);
        let (columns, rows) = match &near {
            Some((x, y)) => (x.start..x.end.min(columns), y.start..y.end.min(rows)),
            None => (0..columns, 0..rows),
        };
        for y in rows {
            for x in columns.clone() {
                let score = template.score(coarse, x, y);
                add_peak(&mut peaks, Hit { score, x, y, size });
            }
        }
        if peaks.is_empty() {
            continue;
        }
        let finer =
            [2 * size, 2 * size - 1, 2 * size + 1].map(|size| Template::new(icon, size, true));
        for peak in peaks {
            for template in finer.iter().flatten() {
                let size = template.size;
                let (columns, rows) = edges.positions(size);
                let around = |at: usize| (2 * at).saturating_sub(2)..2 * at + 3;
                for y in around(peak.y).filter(|y| *y < rows) {
                    for x in around(peak.x).filter(|x| *x < columns) {
                        let score = template.score(edges, x, y);
                        if best.is_none_or(|best| score > best.score) {
                            best = Some(Hit { score, x, y, size });
                        }
                    }
                }
            }
        }
        if best.is_some_and(|best| best.score > WHOLE_SURE) {
            break;
        }
    }
    best
}

/// Keeps the best few places that are not next to a better one.
fn add_peak(peaks: &mut Vec<Hit>, hit: Hit) {
    if peaks.len() == PEAKS && peaks.last().is_some_and(|last| last.score >= hit.score) {
        return;
    }
    let close =
        |other: &Hit| other.x.abs_diff(hit.x) < PEAK_GAP && other.y.abs_diff(hit.y) < PEAK_GAP;
    if peaks.iter().any(|p| close(p) && p.score >= hit.score) {
        return;
    }
    peaks.retain(|p| !close(p));
    let at = peaks.partition_point(|p| p.score > hit.score);
    peaks.insert(at, hit);
    peaks.truncate(PEAKS);
}

/// Compares the icon in cells at each place and a little around it.
fn covered(icon: &Picture, fine: &Picture, places: &[(i32, i32)]) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    for size in COVERED_SIZES {
        let cells = Cells::new(icon, size);
        let (columns, rows) = positions(fine, size);
        let hit = |x: i32, y: i32| {
            let x = usize::try_from(x).ok().filter(|x| *x < columns)?;
            let y = usize::try_from(y).ok().filter(|y| *y < rows)?;
            let score = cells.score(fine, x, y);
            Some(Hit { score, x, y, size })
        };
        let better = |a: &Hit, b: &Hit| a.score.total_cmp(&b.score);
        for (left, top) in places {
            // First every third position, then all around the best of them.
            let around = |x: i32, y: i32, offsets: [i32; 3]| {
                let all = offsets.map(|dy| offsets.map(|dx| (x + dx, y + dy)));
                let hits = all.into_iter().flatten().filter_map(|(x, y)| hit(x, y));
                hits.max_by(better)
            };
            let Some(first) = around(*left, *top, [-3, 0, 3]) else {
                continue;
            };
            let position = |at: usize| i32::try_from(at).unwrap_or(i32::MAX - 1);
            let last = around(position(first.x), position(first.y), [-1, 0, 1]);
            best = best.into_iter().chain(last).max_by(better);
        }
    }
    best
}

/// How many columns and rows an icon of this size can start at.
fn positions(picture: &Picture, size: usize) -> (usize, usize) {
    let count = |length: usize| (length + 1).saturating_sub(size);
    (count(picture.width), count(picture.height))
}

/// Pixels as numbers, one list per colour.
#[derive(Clone)]
struct Picture {
    width: usize,
    height: usize,
    channels: [Vec<f32>; 3],
}

impl Picture {
    /// Averages the source pixels under each new pixel. `step` is how many source
    /// pixels a new one covers, across and down.
    fn shrink(rgb: &[u8], source_width: usize, step: (f64, f64), size: (usize, usize)) -> Self {
        let (width, height) = size;
        let source_height = rgb.len() / (source_width * 3).max(1);
        let across = shares(source_width, step.0, width);
        let down = shares(source_height, step.1, height);
        let mut channels = [(); 3].map(|()| vec![0.0_f32; width * height]);
        // One source row, already shrunk across. Rows are used once or twice.
        let mut row = vec![[0.0_f32; 3]; width];
        let mut row_number = usize::MAX;
        for (y, (first, weights)) in down.iter().enumerate() {
            for (number, weight) in (*first..).zip(weights) {
                if number != row_number {
                    row_number = number;
                    let source = &rgb[number * source_width * 3..][..source_width * 3];
                    for (to, (first, weights)) in row.iter_mut().zip(&across) {
                        let mut sum = [0.0; 3];
                        for (pixel, weight) in
                            source[first * 3..].as_chunks::<3>().0.iter().zip(weights)
                        {
                            for (sum, value) in sum.iter_mut().zip(pixel) {
                                *sum += f32::from(*value) * weight;
                            }
                        }
                        *to = sum;
                    }
                }
                for (color, channel) in channels.iter_mut().enumerate() {
                    let to = &mut channel[y * width..][..width];
                    for (to, from) in to.iter_mut().zip(&row) {
                        *to += from[color] * weight;
                    }
                }
            }
        }
        Self {
            width,
            height,
            channels,
        }
    }

    /// Averages every 2x2 pixels.
    fn half(&self) -> Self {
        let (width, height) = (self.width / 2, self.height / 2);
        let channels = [0, 1, 2].map(|color| {
            let from = &self.channels[color];
            let mut to = Vec::with_capacity(width * height);
            for y in 0..height {
                let upper = &from[2 * y * self.width..][..2 * width];
                let lower = &from[(2 * y + 1) * self.width..][..2 * width];
                let pairs = upper
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(lower.as_chunks::<2>().0);
                to.extend(pairs.map(|(a, b)| (a[0] + a[1] + b[0] + b[1]) / 4.0));
            }
            to
        });
        Self {
            width,
            height,
            channels,
        }
    }

    /// How much brighter it gets to the right and downwards at each pixel. The third
    /// list is empty of any change.
    fn edges(&self) -> Self {
        let [red, green, blue] = &self.channels;
        let colors = red.iter().zip(green).zip(blue);
        let gray: Vec<f32> = colors
            .map(|((r, g), b)| 0.299 * r + 0.587 * g + 0.114 * b)
            .collect();
        let (width, height) = (self.width, self.height);
        let mut channels = [(); 3].map(|()| vec![0.0; gray.len()]);
        for y in 0..height {
            for x in 0..width {
                let at = |x: usize, y: usize| gray[y * width + x];
                let here = y * width + x;
                channels[0][here] = at((x + 1).min(width - 1), y) - at(x.saturating_sub(1), y);
                channels[1][here] = at(x, (y + 1).min(height - 1)) - at(x, y.saturating_sub(1));
            }
        }
        Self {
            width,
            height,
            channels,
        }
    }

    /// An icon in another size.
    fn resized(&self, size: usize) -> Self {
        let step = self.width as f64 / size as f64;
        let shares = shares(self.width, step, size);
        let channels = [0, 1, 2].map(|color| {
            let from = &self.channels[color];
            let mut to = Vec::with_capacity(size * size);
            for (top, down) in &shares {
                for (left, across) in &shares {
                    let mut sum = 0.0;
                    for (y, weight) in (*top..).zip(down) {
                        let row = from[y * self.width + left..].iter().zip(across);
                        sum += row.map(|(value, share)| value * share).sum::<f32>() * weight;
                    }
                    to.push(sum);
                }
            }
            to
        });
        Self {
            width: size,
            height: size,
            channels,
        }
    }
}

/// For each new pixel: the first source pixel under it, and how much of it each
/// source pixel from there on makes up.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn shares(source: usize, step: f64, size: usize) -> Vec<(usize, Vec<f32>)> {
    let last = source.saturating_sub(1);
    let share = |number: usize| {
        let (from, to) = (number as f64 * step, (number + 1) as f64 * step);
        let first = (from as usize).min(last);
        let end = (to.ceil() as usize).clamp(first + 1, last + 1);
        let covered = |pixel: usize| (to.min(pixel as f64 + 1.0) - from.max(pixel as f64)).max(0.0);
        let total: f64 = (first..end).map(covered).sum();
        if total <= 1e-9 {
            return (first, vec![1.0]);
        }
        let weights = (first..end).map(|pixel| (covered(pixel) / total) as f32);
        (first, weights.collect())
    };
    (0..size).map(share).collect()
}

/// A picture with running sums, so that the variation of any rectangle is known
/// at once.
struct Sums {
    picture: Picture,
    /// Per position: the sum of each colour and of all squares above and left of
    /// it. One row and column larger than the picture.
    sums: Vec<[f64; 4]>,
}

impl Sums {
    fn new(picture: Picture) -> Self {
        let stride = picture.width + 1;
        let mut sums = vec![[0.0; 4]; stride * (picture.height + 1)];
        for y in 0..picture.height {
            let mut row = [0.0; 4];
            for x in 0..picture.width {
                for color in 0..3 {
                    let value = f64::from(picture.channels[color][y * picture.width + x]);
                    row[color] += value;
                    row[3] += value * value;
                }
                let above = sums[y * stride + x + 1];
                sums[(y + 1) * stride + x + 1] = [0, 1, 2, 3].map(|i| above[i] + row[i]);
            }
        }
        Self { picture, sums }
    }

    fn positions(&self, size: usize) -> (usize, usize) {
        positions(&self.picture, size)
    }

    fn sum(&self, x: Range<usize>, y: Range<usize>) -> [f64; 4] {
        let stride = self.picture.width + 1;
        let at = |x: usize, y: usize| self.sums[y * stride + x];
        let (a, b, c, d) = (
            at(x.start, y.start),
            at(x.end, y.start),
            at(x.start, y.end),
            at(x.end, y.end),
        );
        [0, 1, 2, 3].map(|i| d[i] - b[i] - c[i] + a[i])
    }
}

/// A rectangle inside an icon.
type Cut = (Range<usize>, Range<usize>);

/// The whole icon in one size, ready to be compared.
struct Template {
    size: usize,
    /// The part that counts, without the edge.
    inner: Range<usize>,
    /// Pieces of that part that do not count.
    without: [Cut; 3],
    /// Less variation than this is nothing to compare.
    flat: f64,
    /// Pixels that count.
    count: f64,
    /// Difference from the average, 0 where it does not count.
    channels: [Vec<f32>; 3],
    /// Length of that as a vector.
    norm: f64,
}

impl Template {
    /// `None` for an icon of one flat colour. `edges` is for a picture of edges.
    fn new(icon: &Picture, size: usize, edges: bool) -> Option<Self> {
        let mut resized = icon.resized(size);
        if edges {
            resized = resized.edges();
        }
        let flat = f64::from(if edges { NO_EDGES } else { FLAT });
        // First pixel whose middle is behind this part of the icon.
        let edge = |hundredths: usize| (size * hundredths + 50) / 100;
        let inner = edge(8)..edge(92);
        let without = [
            // The diamonds, and the rest of the season mark.
            (inner.start..edge(25), inner.clone()),
            (edge(25)..edge(32), inner.start..edge(32)),
            // Damage type or ammunition.
            (edge(60)..inner.end, edge(70)..inner.end),
        ];
        let counts = |x: usize, y: usize| {
            inner.contains(&x)
                && inner.contains(&y)
                && !without
                    .iter()
                    .any(|(columns, rows)| columns.contains(&x) && rows.contains(&y))
        };
        let cells = || (0..size * size).filter(|i| counts(i % size, i / size));
        let count = cells().count() as f64;
        let mut squares = 0.0;
        let channels = resized.channels.map(|channel| {
            let mean = cells().map(|i| f64::from(channel[i])).sum::<f64>() / count;
            let mut difference = vec![0.0_f32; size * size];
            for i in cells() {
                let value = f64::from(channel[i]) - mean;
                squares += value * value;
                #[allow(clippy::cast_possible_truncation)]
                let value = value as f32;
                difference[i] = value;
            }
            difference
        });
        (squares / (3.0 * count) >= flat).then(|| Self {
            size,
            inner,
            without,
            flat,
            count,
            channels,
            norm: squares.sqrt(),
        })
    }

    /// Similarity with the picture at this position, up to 1. 0 for a flat area.
    fn score(&self, sums: &Sums, x: usize, y: usize) -> f32 {
        let part = |(columns, rows): &Cut| {
            sums.sum(
                x + columns.start..x + columns.end,
                y + rows.start..y + rows.end,
            )
        };
        let all = part(&(self.inner.clone(), self.inner.clone()));
        let [a, b, c] = [0, 1, 2].map(|piece: usize| part(&self.without[piece]));
        let total = [0, 1, 2, 3].map(|i| all[i] - a[i] - b[i] - c[i]);
        let squares = total[..3].iter().map(|sum| sum * sum).sum::<f64>() / self.count;
        let spread = total[3] - squares;
        if spread < self.flat * 3.0 * self.count {
            return 0.0;
        }
        let width = sums.picture.width;
        let mut product = 0.0;
        for (channel, icon) in sums.picture.channels.iter().zip(&self.channels) {
            for row in self.inner.clone() {
                let from = (y + row) * width + x + self.inner.start;
                let icon = &icon[row * self.size..][self.inner.clone()];
                product += dot(&channel[from..from + icon.len()], icon);
            }
        }
        #[allow(clippy::cast_possible_truncation)]
        let score = (f64::from(product) / (self.norm * spread.sqrt())) as f32;
        score
    }
}

/// In groups of eight, so that the compiler can use vector instructions.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sums = [0.0_f32; 8];
    for (a, b) in a.iter().zip(b) {
        for i in 0..8 {
            sums[i] += a[i] * b[i];
        }
    }
    let rest = a_rest.iter().zip(b_rest);
    sums.iter().sum::<f32>() + rest.map(|(a, b)| a * b).sum::<f32>()
}

/// One cell of an icon.
struct Cell {
    columns: Range<usize>,
    rows: Range<usize>,
    /// Difference from the average, per colour.
    pixels: [Vec<f32>; 3],
    norm: f32,
    /// Its part of all the variation in the icon.
    weight: f32,
}

/// An icon cut into cells.
struct Cells(Vec<Cell>);

impl Cells {
    fn new(icon: &Picture, size: usize) -> Self {
        let icon = icon.resized(size);
        let range = |number: usize| number * size / CELLS..(number + 1) * size / CELLS;
        let mut cells = Vec::new();
        for (row, column) in (0..CELLS).flat_map(|y| (0..CELLS).map(move |x| (y, x))) {
            let (columns, rows) = (range(column), range(row));
            let (pixels, squares) = differences(&icon, &columns, &rows);
            if !is_flat(squares, pixels[0].len()) {
                cells.push(Cell {
                    columns,
                    rows,
                    pixels,
                    norm: squares.sqrt(),
                    weight: squares,
                });
            }
        }
        let total: f32 = cells.iter().map(|cell| cell.weight).sum();
        for cell in &mut cells {
            cell.weight /= total;
        }
        Self(cells)
    }

    /// Average similarity of the best cells.
    fn score(&self, picture: &Picture, x: usize, y: usize) -> f32 {
        let mut scores: Vec<(f32, f32)> = self
            .0
            .iter()
            .map(|cell| {
                let columns = x + cell.columns.start..x + cell.columns.end;
                let rows = y + cell.rows.start..y + cell.rows.end;
                let (pixels, squares) = differences(picture, &columns, &rows);
                if is_flat(squares, pixels[0].len()) {
                    return (0.0, cell.weight);
                }
                let product: f32 = (0..3).map(|i| dot(&pixels[i], &cell.pixels[i])).sum();
                (product / (cell.norm * squares.sqrt()), cell.weight)
            })
            .collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (mut sum, mut left) = (0.0, VISIBLE);
        for (score, weight) in scores {
            let part = weight.min(left);
            sum += score * part;
            left -= part;
        }
        sum / VISIBLE
    }
}

fn is_flat(squares: f32, pixels: usize) -> bool {
    squares < FLAT * 3.0 * pixels as f32
}

/// The pixels of a rectangle less their average, and the sum of their squares.
fn differences(
    picture: &Picture,
    columns: &Range<usize>,
    rows: &Range<usize>,
) -> ([Vec<f32>; 3], f32) {
    let mut squares = 0.0;
    let pixels = [0, 1, 2].map(|color| {
        let row = |y: usize| &picture.channels[color][y * picture.width..][columns.clone()];
        let mut values: Vec<f32> = rows.clone().flat_map(row).copied().collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        for value in &mut values {
            *value -= mean;
            squares += *value * *value;
        }
        values
    });
    (pixels, squares)
}

/// How well one gun was found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GunSeen {
    /// Best similarity, in thousandths. 1000 is the same picture.
    pub score: i32,
    /// Which of its looks that is, counted from 0.
    pub look: usize,
    /// Where it is, if the similarity is high enough.
    pub area: Option<Area>,
}

/// The result of a [`GunSearch`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GunsSeen {
    /// Duality.
    pub duality: GunSeen,
    /// Lorentz Driver.
    pub lorentz: GunSeen,
    /// Found by the parts of the icon that are not covered.
    pub covered: bool,
}

#[cfg(test)]
mod tests;
