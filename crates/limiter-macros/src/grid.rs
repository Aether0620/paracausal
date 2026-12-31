//! Finds the loadout slots in pictures of the loadout page.
//!
//! The slots are squares of 117 reference pixels, 128 apart, side by side and
//! below each other. No picture of the game is needed for that: the search looks
//! for the lines of such a grid, whatever is in the squares.
//!
//! 1. The picture is shrunk to one pixel per 2 reference pixels. How strong a
//!    line must be depends on the contrast and noise of the picture.
//! 2. The lengths of light, neutral, upright lines suggest the size of the slots.
//!    The usual sizes for the window are tried as well.
//! 3. For each size, every place is rated by how much of the four sides of a
//!    square is there. From each good square, the search goes on to its
//!    neighbours. The largest regular group wins.
//! 4. The grid is measured on the full picture, along all its lines at once. Its
//!    borders must be light and without colour.
//!
//! [`page`] first looks where the slots were the last time, which is quick.

use std::sync::Arc;

use crate::guns::shares;
use crate::image::{Area, Scale, ScreenImage, REFERENCE};
use crate::swaps::SLOT_COUNT;
use crate::types::Point;

/// Size of a slot and distance between two, in reference pixels.
const SLOT: f64 = 117.0;
const PITCH: f64 = 128.0;
/// Interface sizes, compared to the usual one for the window.
const SMALLEST: f64 = 0.62;
const LARGEST: f64 = 1.58;
/// Factor between two sizes that are tried.
const SIZE_STEP: f64 = 1.022;
/// Reference pixels per pixel of the shrunk picture.
const COARSE: f64 = 2.0;

const MAX_COLUMNS: usize = 6;
/// Fewer squares could be something else.
const MIN_SEEN: usize = 6;
const MIN_CLEAR: usize = 4;
/// A square counts from this much of its sides.
const CELL_MIN: f32 = 0.45;
/// Slots of one grid have at least this share of the middle one's rating,
const ALIKE: f32 = 0.7;
/// and one alone in its row or column has this,
const CLEAR: f32 = 0.85;
/// or most of a row has at least this.
const FAINT: f32 = 0.35;
/// What the clear squares of a grid need on average.
const GRID_MIN: f32 = 0.55;
/// Up to nine guns of the inventory look much like a small page, in as many columns.
const GUN_COLUMNS: usize = 3;
const GUN_ROWS: usize = 3;
/// What slots need on average to be in exactly the place that is known.
const KNOWN_MIN: f32 = 0.8;
/// Poor squares do not make a grid better.
const WEAK: f32 = 0.4;

/// What a grid around the click points needs on average.
const PAGE_MIN: f32 = 0.45;
/// Fewer click points do not show the size of the grid.
const FEW_POINTS: usize = 4;
/// Click points are at most this far off their grid on average, in pitches.
const MAX_OFF: f64 = 0.35;

/// Grey values, row by row.
struct Gray {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Gray {
    /// The part of the picture that `area` covers. It must not reach outside.
    fn new(image: &ScreenImage, area: Area) -> Self {
        let side = |side: i32| usize::try_from(side).unwrap_or(0);
        let whole = image.area();
        let (left, top) = (side(area.x - whole.x), side(area.y - whole.y));
        let (width, height) = (side(area.width), side(area.height));
        let pixels = image.rgb().as_chunks::<3>().0;
        let rows = pixels.chunks_exact(side(whole.width).max(1));
        let mut values = Vec::with_capacity(width * height);
        for row in rows.skip(top).take(height) {
            values.extend(row[left..left + width].iter().map(|[r, g, b]| {
                f32::from(*r) * 0.299 + f32::from(*g) * 0.587 + f32::from(*b) * 0.114
            }));
        }
        Self {
            width,
            height,
            values,
        }
    }

    /// Averages `step` by `step` pixels.
    fn shrink(&self, step: f64) -> Self {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = |pixels: usize| (pixels as f64 / step + 1e-6) as usize;
        let (width, height) = (size(self.width), size(self.height));
        let across = shares(self.width, step, width);
        let down = shares(self.height, step, height);
        let mut values = vec![0.0; width * height];
        for (to, (first, weights)) in values.chunks_exact_mut(width.max(1)).zip(&down) {
            for (y, weight) in (*first..).zip(weights) {
                let row = &self.values[y * self.width..][..self.width];
                for (to, (first, shares)) in to.iter_mut().zip(&across) {
                    let from = row[*first..].iter().zip(shares);
                    *to += from.map(|(v, share)| v * share).sum::<f32>() * weight;
                }
            }
        }
        Self {
            width,
            height,
            values,
        }
    }

    /// The change across (`along_x`) or down around each pixel.
    fn edges(&self, along_x: bool) -> Vec<f32> {
        let (width, height) = (self.width, self.height);
        let mut edges = vec![0.0; width * height];
        if width < 3 || height < 3 {
            return edges;
        }
        if along_x {
            let rows = self.values.chunks_exact(width);
            for (to, from) in edges.chunks_exact_mut(width).zip(rows) {
                for (to, pair) in to[1..width - 1].iter_mut().zip(from.windows(3)) {
                    *to = (pair[2] - pair[0]).abs();
                }
            }
        } else {
            for y in 1..height - 1 {
                let above = &self.values[(y - 1) * width..][..width];
                let below = &self.values[(y + 1) * width..][..width];
                let to = edges[y * width..][..width].iter_mut();
                for (to, (above, below)) in to.zip(above.iter().zip(below)) {
                    *to = (below - above).abs();
                }
            }
        }
        edges
    }

    /// Difference between the bright and the dark parts.
    fn contrast(&self) -> f32 {
        let mut some: Vec<f32> = self.values.iter().step_by(11).copied().collect();
        quantile(&mut some, 0.95) - quantile(&mut some, 0.05)
    }
}

fn quantile(values: &mut [f32], part: f64) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let at = ((values.len() - 1) as f64 * part) as usize;
    *values.select_nth_unstable_by(at, f32::total_cmp).1
}

/// The lines in a picture as running sums, so that the share of any stretch that
/// is a line is known at once.
struct Lines {
    width: usize,
    height: usize,
    /// Sums down each column of the upright lines. One row more than the picture.
    upright: Vec<f32>,
    /// Sums along each row of the level lines. One column more.
    level: Vec<f32>,
    /// What counts as a full line.
    full: f32,
}

impl Lines {
    fn new(picture: &Gray) -> Self {
        let (width, height) = (picture.width, picture.height);
        let (across, down) = (picture.edges(true), picture.edges(false));
        let both = across.iter().chain(&down);
        let mut some: Vec<f32> = both.step_by(7).copied().collect();
        let noise = quantile(&mut some, 0.5);
        let full = (picture.contrast() * 0.05).max(noise * 3.0).max(2.0);

        let mut upright = vec![0.0; width * (height + 1)];
        let mut level = vec![0.0; (width + 1) * height];
        for y in 0..height {
            let (done, rest) = upright.split_at_mut((y + 1) * width);
            let above = &done[y * width..];
            let edges = &across[y * width..][..width];
            for ((to, above), edge) in rest.iter_mut().zip(above).zip(edges) {
                *to = above + (edge / full).min(1.0);
            }
            let mut sum = 0.0;
            let row = &mut level[y * (width + 1) + 1..][..width];
            for (to, edge) in row.iter_mut().zip(&down[y * width..]) {
                sum += (edge / full).min(1.0);
                *to = sum;
            }
        }
        Self {
            width,
            height,
            upright,
            level,
            full,
        }
    }

    /// Rates every place for the top left corner of a square of this size.
    fn squares(&self, size: usize) -> Squares {
        let columns = self.width.saturating_sub(size + 1);
        let rows = self.height.saturating_sub(size + 1);
        if size < 8 || columns == 0 || rows == 0 {
            return Squares::default();
        }
        // The corners can be cut or rounded.
        let inset = size / 8;
        let length = size - 2 * inset;
        let share = 1.0 / length as f32;
        let stride = columns + size;
        // The strongest line within a pixel of each place, so that the size need
        // not fit exactly.
        let mut left = vec![0.0; stride * rows];
        let mut line = vec![0.0; self.width];
        for (y, to) in left.chunks_exact_mut(stride).enumerate() {
            let from = &self.upright[(y + inset) * self.width..][..self.width];
            let end = &self.upright[(y + inset + length) * self.width..][..self.width];
            for (to, (from, end)) in line.iter_mut().zip(from.iter().zip(end)) {
                *to = (end - from) * share;
            }
            to[0] = line[0].max(line[1]);
            for (to, near) in to[1..].iter_mut().zip(line.windows(3)) {
                *to = near[0].max(near[1]).max(near[2]);
            }
        }
        let mut level = vec![0.0; columns * self.height];
        for (y, to) in level.chunks_exact_mut(columns).enumerate() {
            let row = &self.level[y * (self.width + 1)..][..=self.width];
            let ends = row[inset..].iter().zip(&row[inset + length..]);
            for (to, (from, end)) in to.iter_mut().zip(ends) {
                *to = (end - from) * share;
            }
        }
        let mut top = vec![0.0; columns * (rows + size)];
        for (y, to) in top.chunks_exact_mut(columns).enumerate() {
            let row = |y: usize| &level[y * columns..][..columns];
            let near = row(y.saturating_sub(1)).iter().zip(row(y)).zip(row(y + 1));
            for (to, ((a, b), c)) in to.iter_mut().zip(near) {
                *to = a.max(*b).max(*c);
            }
        }

        // How much of a line is there by chance.
        let mean = |values: &[f32]| (values.iter().sum::<f32>() / values.len() as f32).min(0.9);
        let (chance_left, chance_top) = (mean(&left), mean(&top));
        let rate = |value: f32, chance: f32| ((value - chance) / (1.0 - chance)).max(0.0);
        let mut ratings = vec![0.0; columns * rows];
        for (y, to) in ratings.chunks_exact_mut(columns).enumerate() {
            let left = &left[y * stride..][..stride];
            let above = &top[y * columns..][..columns];
            let below = &top[(y + size) * columns..][..columns];
            let sides = left.iter().zip(&left[size..]).zip(above.iter().zip(below));
            for (to, ((left, right), (above, below))) in to.iter_mut().zip(sides) {
                let (a, b) = (rate(*left, chance_left), rate(*right, chance_left));
                let (c, d) = (rate(*above, chance_top), rate(*below, chance_top));
                *to = (a + b + c + d + a.min(b).min(c.min(d))) / 5.0;
            }
        }
        Squares {
            columns,
            rows,
            ratings,
        }
    }
}

impl Lines {
    /// The best regular arrangement of squares, for this many pixels per
    /// reference pixel.
    fn lattice(&self, scale: f64) -> Option<Lattice> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = |value: f64| value.round() as usize;
        let peaks = self.squares(whole(SLOT * scale)).peaks(whole(6.0 * scale));
        peaks.lattice(PITCH * scale)
    }
}

/// How much of a square there is at each place.
#[derive(Default)]
struct Squares {
    columns: usize,
    rows: usize,
    ratings: Vec<f32>,
}

impl Squares {
    fn at(&self, x: i64, y: i64) -> f32 {
        let place = |at: i64, end: usize| usize::try_from(at).ok().filter(|at| *at < end);
        match (place(x, self.columns), place(y, self.rows)) {
            (Some(x), Some(y)) => self.ratings[y * self.columns + x],
            _ => 0.0,
        }
    }

    /// The best rating within a pixel.
    fn near(&self, x: f64, y: f64) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (x.round() as i64, y.round() as i64);
        let around = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy)));
        around.map(|(x, y)| self.at(x, y)).fold(0.0, f32::max)
    }

    /// Places that are clearly a square and better than all others within `gap`.
    fn peaks(&self, gap: usize) -> Peaks {
        let gap = gap.max(1);
        let across = self.columns.div_ceil(gap);
        let mut tiles: Vec<Option<Peak>> = vec![None; across * self.rows.div_ceil(gap)];
        if self.columns > 0 {
            for (y, row) in self.ratings.chunks_exact(self.columns).enumerate() {
                for (x, rating) in row.iter().copied().enumerate() {
                    if rating >= CELL_MIN {
                        let tile = &mut tiles[y / gap * across + x / gap];
                        if tile.is_none_or(|best| best.rating < rating) {
                            *tile = Some(Peak { x, y, rating });
                        }
                    }
                }
            }
        }
        let mut peaks = Peaks { gap, across, tiles };
        #[allow(clippy::cast_precision_loss)]
        let reach = gap as f64;
        let beaten = |index: usize| {
            let Some(peak) = peaks.tiles[index] else {
                return false;
            };
            let best = peaks.best_near(peak.x as f64, peak.y as f64, reach, |_| true);
            best.is_some_and(|best| best != index)
        };
        let beaten: Vec<bool> = (0..peaks.tiles.len()).map(beaten).collect();
        for (tile, beaten) in peaks.tiles.iter_mut().zip(beaten) {
            if beaten {
                *tile = None;
            }
        }
        peaks
    }
}

/// A place that looks like a square.
#[derive(Debug, Clone, Copy)]
struct Peak {
    x: usize,
    y: usize,
    rating: f32,
}

/// At most one place per tile of `gap` pixels.
struct Peaks {
    gap: usize,
    across: usize,
    tiles: Vec<Option<Peak>>,
}

impl Peaks {
    /// The best one that is allowed and at most `reach` away, by its tile. Of equal
    /// ones the first.
    fn best_near(
        &self,
        x: f64,
        y: f64,
        reach: f64,
        allowed: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        if self.across == 0 || x + reach < 0.0 || y + reach < 0.0 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let tiles = |at: f64| {
            let tile = |at: f64| at.max(0.0) as usize / self.gap;
            tile(at - reach)..=tile(at + reach)
        };
        let mut best: Option<(f32, usize)> = None;
        for row in tiles(y) {
            for column in tiles(x).take_while(|column| *column < self.across) {
                let index = row * self.across + column;
                let Some(peak) = self.tiles.get(index).copied().flatten() else {
                    continue;
                };
                let away = (peak.x as f64 - x).abs().max((peak.y as f64 - y).abs());
                let better = best.is_none_or(|(rating, _)| peak.rating > rating);
                if away <= reach && better && allowed(index) {
                    best = Some((peak.rating, index));
                }
            }
        }
        best.map(|(_, index)| index)
    }

    /// The best regular arrangement of squares.
    fn lattice(&self, pitch: f64) -> Option<Lattice> {
        let rating = |index: &usize| self.tiles[*index].map_or(0.0, |peak| peak.rating);
        let mut seeds: Vec<usize> = (0..self.tiles.len())
            .filter(|index| self.tiles[*index].is_some())
            .collect();
        seeds.sort_by(|a, b| rating(b).total_cmp(&rating(a)));
        let mut used = vec![false; self.tiles.len()];
        let mut best: Option<Lattice> = None;
        for seed in seeds {
            if std::mem::replace(&mut used[seed], true) {
                continue;
            }
            let cell = |index: usize, column: i32, row: i32| {
                self.tiles[index].map(|peak| Cell {
                    column,
                    row,
                    x: peak.x as f64,
                    y: peak.y as f64,
                    rating: peak.rating,
                })
            };
            let mut cells: Vec<Cell> = cell(seed, 0, 0).into_iter().collect();
            let mut next = 0;
            while let Some(from) = cells.get(next).copied() {
                next += 1;
                for (right, down) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                    // One of them may be covered.
                    for steps in [1, 2] {
                        let (column, row) = (from.column + right * steps, from.row + down * steps);
                        if cells.iter().any(|c| (c.column, c.row) == (column, row)) {
                            break;
                        }
                        let x = from.x + f64::from(right * steps) * pitch;
                        let y = from.y + f64::from(down * steps) * pitch;
                        let reach = 1.0 + f64::from(steps);
                        let found = self.best_near(x, y, reach, |index| !used[index]);
                        if let Some(index) = found {
                            used[index] = true;
                            cells.extend(cell(index, column, row));
                            break;
                        }
                    }
                }
            }
            if let Some(lattice) = Lattice::new(cells) {
                if best.as_ref().is_none_or(|b| lattice.total() > b.total()) {
                    best = Some(lattice);
                }
            }
        }
        best
    }
}

/// Column and row in a grid, and where that is in pixels.
type Place = ((f64, f64), (f64, f64));

/// A square in a regular arrangement, with its top left corner.
#[derive(Debug, Clone, Copy)]
struct Cell {
    column: i32,
    row: i32,
    x: f64,
    y: f64,
    rating: f32,
}

/// Squares at equal distances. Columns and rows count from 0.
struct Lattice {
    cells: Vec<Cell>,
    columns: i32,
    rows: i32,
}

impl Lattice {
    /// Leaves out what does not belong to a rectangle of squares. Only the last
    /// row may be shorter.
    fn new(mut cells: Vec<Cell>) -> Option<Self> {
        let mut ratings: Vec<f32> = cells.iter().map(|cell| cell.rating).collect();
        let middle = quantile(&mut ratings, 0.5);
        let (least, clear) = (middle * ALIKE, middle * CLEAR);
        cells.retain(|cell| cell.rating >= least);
        loop {
            let left = cells.iter().map(|cell| cell.column).min()?;
            let right = cells.iter().map(|cell| cell.column).max()?;
            let top = cells.iter().map(|cell| cell.row).min()?;
            let bottom = cells.iter().map(|cell| cell.row).max()?;
            let (columns, rows) = (right - left + 1, bottom - top + 1);
            // One clear square is enough: the others can be covered.
            let thin = |of: i32, belongs: &dyn Fn(&Cell) -> bool| {
                let count = cells.iter().filter(|cell| belongs(cell)).count();
                let clear = cells.iter().any(|c| belongs(c) && c.rating >= clear);
                !clear && i32::try_from(2 * count).unwrap_or(i32::MAX) < of
            };
            let drop: Box<dyn Fn(&Cell) -> bool> = if thin(rows, &|cell| cell.column == left) {
                Box::new(move |cell| cell.column == left)
            } else if thin(rows, &|cell| cell.column == right) {
                Box::new(move |cell| cell.column == right)
            } else if thin(columns, &|cell| cell.row == top) {
                Box::new(move |cell| cell.row == top)
            } else if !cells.iter().any(|c| (c.column, c.row) == (left, bottom))
                && thin(columns, &|cell| cell.row == bottom)
            {
                Box::new(move |cell| cell.row == bottom)
            } else {
                for cell in &mut cells {
                    cell.column -= left;
                    cell.row -= top;
                }
                return Some(Self {
                    cells,
                    columns,
                    rows,
                });
            };
            cells.retain(|cell| !drop(cell));
        }
    }

    /// Only what is above a poor rating counts, or many poor squares would beat a
    /// few good ones.
    fn total(&self) -> f32 {
        self.cells.iter().map(|cell| cell.rating - WEAK).sum()
    }

    /// Fits the distance between squares, and the first one, to all of them.
    fn regress(&self) -> Option<(f64, f64, f64)> {
        let places = self.cells.iter();
        regress(places.map(|c| ((f64::from(c.column), f64::from(c.row)), (c.x, c.y))))
    }
}

/// From positions in a grid and on the screen: x and y of the first, and the
/// pitch. `None` if they do not show the pitch.
fn regress(places: impl Iterator<Item = Place> + Clone) -> Option<(f64, f64, f64)> {
    let count = places.clone().count() as f64;
    let mean = |of: fn(Place) -> f64| places.clone().map(of).sum::<f64>() / count;
    let (column, row) = (mean(|p| p.0 .0), mean(|p| p.0 .1));
    let (x, y) = (mean(|p| p.1 .0), mean(|p| p.1 .1));
    let (mut product, mut squares) = (0.0, 0.0);
    for ((c, r), (px, py)) in places {
        product += (c - column) * (px - x) + (r - row) * (py - y);
        squares += (c - column).powi(2) + (r - row).powi(2);
    }
    let pitch = product / squares;
    (squares > 0.5 && pitch > 0.0).then_some((x - column * pitch, y - row * pitch, pitch))
}

/// The slots found in one picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grid {
    /// Middle of each slot on the screen, left to right, then down.
    pub slots: Vec<Point>,
    pub columns: usize,
    /// Width and height of a slot.
    pub size: i32,
}

impl Grid {
    /// Whether both show the same slots, within a pixel.
    pub fn agrees(&self, other: &Grid) -> bool {
        let near = |a: &Point, b: &Point| a.x.abs_diff(b.x) <= 1 && a.y.abs_diff(b.y) <= 1;
        let mut pairs = self.slots.iter().zip(&other.slots);
        (self.slots.len(), self.columns) == (other.slots.len(), other.columns)
            && pairs.all(|(a, b)| near(a, b))
    }
}

/// What a search for the slots saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Look {
    pub grid: Option<Grid>,
    /// The best arrangement of squares, in words for the user.
    pub best: String,
}

/// Looks for the loadout slots anywhere in the picture. Takes the sizes that the
/// borders in it suggest and the usual ones for the window. `thorough` tries all
/// others as well if that finds nothing, which takes longer.
pub(crate) fn find(image: &ScreenImage, thorough: bool) -> Look {
    search(image, thorough).unwrap_or_else(|| Look {
        grid: None,
        best: "nothing that looks like squares side by side".into(),
    })
}

/// Pixels per pixel of the shrunk picture.
fn coarse_step(game: Area) -> Option<f64> {
    Some((COARSE * Scale::of(game)?.factor).max(1.0))
}

/// Interface sizes in screen pixels per reference pixel, if the menu fills the
/// height or the width of the window.
fn usual_sizes(game: Area) -> [f64; 2] {
    let width = f64::from(game.width) / REFERENCE.0;
    let height = f64::from(game.height) / REFERENCE.1;
    [width.min(height), width.max(height)]
}

/// Adds a size unless there is one like it.
fn add_size(sizes: &mut Vec<f64>, size: f64) {
    if !sizes.iter().any(|s| (s / size - 1.0).abs() < 0.008) {
        sizes.push(size);
    }
}

fn search(image: &ScreenImage, thorough: bool) -> Option<Look> {
    let factor = Scale::of(image.game())?.factor;
    let step = coarse_step(image.game())?;
    let small = Gray::new(image, image.area()).shrink(step);
    if small.values.is_empty() {
        return None;
    }
    let lines = Lines::new(&small);

    let borders = border_sizes(image, factor);
    let mut usual = Vec::new();
    for size in usual_sizes(image.game()) {
        for number in [0, 1, -1] {
            add_size(&mut usual, size * SIZE_STEP.powi(number));
        }
    }
    let all = std::iter::successors(Some(SMALLEST), |size| Some(size * SIZE_STEP));
    let all = all.take_while(|size| *size < LARGEST * SIZE_STEP);
    let all: Vec<f64> = all.map(|size| size * factor).collect();

    let mut last = None;
    let mut best: Option<Lattice> = None;
    let mut done: Vec<f64> = Vec::new();
    for sizes in [borders, usual, all]
        .iter()
        .take(if thorough { 3 } else { 2 })
    {
        for size in sizes {
            let count = done.len();
            add_size(&mut done, *size);
            if done.len() == count {
                continue;
            }
            if let Some(lattice) = lines.lattice(size / step) {
                if best.as_ref().is_none_or(|b| lattice.total() > b.total()) {
                    best = Some(lattice);
                }
            }
        }
        let Some(lattice) = &best else { continue };
        let Some((look, pitch)) = measure(image, &lines, lattice, step) else {
            continue;
        };
        if look.grid.is_some() {
            // The size was only nearly right, so some squares may be missing.
            let again = lines.lattice(pitch / PITCH / step);
            let more = again.filter(|again| again.total() > lattice.total());
            let more = more.and_then(|again| measure(image, &lines, &again, step));
            return Some(match more {
                Some((better, _)) if better.grid.is_some() => better,
                _ => look,
            });
        }
        last = Some(look);
    }
    last
}

/// Measures a grid on the full picture, and decides whether it is the loadouts.
/// Also returns the pitch.
fn measure(
    image: &ScreenImage,
    lines: &Lines,
    lattice: &Lattice,
    step: f64,
) -> Option<(Look, f64)> {
    let mut fit = Fit::new(image, lattice, step, lines.full)?;
    let mut shape = fit.shape(lines, step)?;
    let whole = fit.lattice(&shape, step)?;
    if (whole.columns, whole.rows) != (lattice.columns, lattice.rows) {
        // More lines show the pitch better.
        if let Some(mut better) = Fit::new(image, &whole, step, lines.full) {
            if let Some(again) = better.shape(lines, step).filter(|s| s.seen >= shape.seen) {
                (fit, shape) = (better, again);
            }
        }
    }
    let area = image.area();
    #[allow(clippy::cast_possible_truncation)]
    let pixel = |value: f64| value.round() as i32;
    let place = |index: usize| Point {
        x: area.x + pixel(fit.x + fit.pitch * (index % shape.columns) as f64),
        y: area.y + pixel(fit.y + fit.pitch * (index / shape.columns) as f64),
    };
    let size = pixel(fit.pitch * SLOT / PITCH);
    let first = place(0);
    let of = |n: usize, name: &str| format!("{n} {name}{}", if n == 1 { "" } else { "s" });
    let mut best = format!(
        "{} and {}, {} of {size} px, {} px apart, the first at {}, {} in a window of {} x {}, \
         match {} %",
        of(shape.columns, "column"),
        of(shape.count.div_ceil(shape.columns), "row"),
        of(shape.seen, "square"),
        pixel(fit.pitch),
        first.x - image.game().x,
        first.y - image.game().y,
        image.game().width,
        image.game().height,
        pixel(f64::from(shape.match_) * 100.0),
    );
    let mut problem = shape.problem();
    let mut grid = None;
    if problem.is_none() {
        let found = Grid {
            slots: (0..shape.count).map(place).collect(),
            columns: shape.columns,
            size,
        };
        if found.is_light(image) {
            grid = Some(found);
        } else {
            problem = Some("without light borders");
        }
    }
    if let Some(problem) = problem {
        best = format!("{best} ({problem})");
    }
    Some((Look { grid, best }, fit.pitch))
}

/// Light and nearly without colour, as the borders of the slots are.
fn is_neutral([r, g, b]: [i32; 3]) -> bool {
    let most = r.max(g).max(b);
    most - r.min(g).min(b) <= most / 5 + 10
}

fn level([r, g, b]: [i32; 3]) -> i32 {
    (299 * r + 587 * g + 114 * b) / 1000
}

/// The two most frequent lengths of light, neutral, upright lines with something
/// darker beside them, as interface sizes in screen pixels per reference pixel.
fn border_sizes(image: &ScreenImage, factor: f64) -> Vec<f64> {
    let side = |side: i32| usize::try_from(side).unwrap_or(0);
    let width = side(image.area().width);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let length = |size: f64| (SLOT * factor * size) as usize;
    let (least, most) = (length(SMALLEST), length(LARGEST) + 2);
    // Reaches from any part of a border into the gap between two slots, for small
    // and large ones.
    let [near, far] = [3.5, 8.0].map(|pixels: f64| length(pixels / SLOT).max(2));
    if width <= 2 * far {
        return Vec::new();
    }
    // Lines that go on in each column, and how many pixels in a row were missing.
    let mut running: Vec<(u16, u16)> = vec![(0, 0); width];
    let mut votes = vec![0_u32; most + 3];
    let mut gray = vec![0_i32; width];
    let rows = image.rgb().as_chunks::<3>().0.chunks_exact(width);
    let end = [[0_u8; 3]].repeat(width);
    for row in rows.chain([&end[..], &end[..]]) {
        for (gray, pixel) in gray.iter_mut().zip(row) {
            *gray = level(pixel.map(i32::from));
        }
        for x in far..width - far {
            let here = gray[x];
            let beside = gray[x - near]
                .min(gray[x + near])
                .min(gray[x - far])
                .min(gray[x + far]);
            let (length, missing) = &mut running[x];
            if here >= beside + 12 && is_neutral(row[x].map(i32::from)) {
                *length = length.saturating_add(1 + *missing);
                *missing = 0;
            } else if *length > 0 {
                *missing += 1;
                if *missing > 1 {
                    if let Some(votes) = votes.get_mut(usize::from(*length)) {
                        *votes += 1;
                    }
                    (*length, *missing) = (0, 0);
                }
            }
        }
    }
    let mut sizes: Vec<(u32, usize)> = (least.max(8)..=most)
        .map(|length| {
            (
                votes[length - 1] + votes[length] + votes[length + 1],
                length,
            )
        })
        .collect();
    sizes.sort_by(|a, b| b.cmp(a));
    let mut found: Vec<usize> = Vec::new();
    for (votes, length) in sizes {
        let new = found.iter().all(|other| other.abs_diff(length) > 2);
        // At least two sides of a border that is two pixels wide.
        if votes >= 4 && new && found.len() < 2 {
            found.push(length);
        }
    }
    found.into_iter().map(|at| at as f64 / SLOT).collect()
}

impl Grid {
    /// Whether the borders are lighter than the gaps beside them, and without
    /// colour, on at least half of the slots.
    fn is_light(&self, image: &ScreenImage) -> bool {
        let area = image.area();
        let pixels = image.rgb().as_chunks::<3>().0;
        // The average around a slot, this far from its middle.
        let ring = |slot: &Point, distance: i32| {
            let (mut sum, mut count) = ([0_i32; 3], 0);
            let reach = self.size * 2 / 5;
            for along in -reach..=reach {
                for (dx, dy) in [
                    (along, distance),
                    (along, -distance),
                    (distance, along),
                    (-distance, along),
                ] {
                    let x = slot.x.saturating_sub(area.x).saturating_add(dx);
                    let y = slot.y.saturating_sub(area.y).saturating_add(dy);
                    if (0..area.width).contains(&x) && (0..area.height).contains(&y) {
                        let at = usize::try_from(y * area.width + x).unwrap_or(0);
                        for (sum, value) in sum.iter_mut().zip(pixels[at]) {
                            *sum += i32::from(value);
                        }
                        count += 1;
                    }
                }
            }
            sum.map(|sum| sum / count.max(1))
        };
        let light = |slot: &&Point| {
            // A border is 3 of 88 pixels wide, and the gap 8.
            let border = [16, 14, 18].map(|part| ring(slot, self.size / 2 - self.size / part / 3));
            let border = border.into_iter().max_by_key(|c| level(*c));
            let gap = ring(slot, self.size / 2 + (self.size / 22).max(2));
            border.is_some_and(|border| is_neutral(border) && level(border) >= level(gap) + 5)
        };
        2 * self.slots.iter().filter(light).count() >= self.slots.len()
    }

    /// The grid that these slots are, from left to right and then down. `None` if
    /// they are not regular.
    pub fn from_slots(slots: Vec<Point>) -> Option<Self> {
        let first = *slots.first()?;
        let columns = slots
            .iter()
            .skip(1)
            .position(|slot| slot.x <= first.x.saturating_add(2));
        let columns = columns.map_or(slots.len(), |count| count + 1);
        let pitch = f64::from(slots.get(1)?.x.checked_sub(first.x)?);
        let pitch = if columns > 2 {
            (f64::from(slots[columns - 1].x) - f64::from(first.x)) / (columns - 1) as f64
        } else {
            pitch
        };
        let regular = pitch >= 8.0
            && slots.iter().enumerate().all(|(index, slot)| {
                let x = f64::from(first.x) + (index % columns) as f64 * pitch;
                let y = f64::from(first.y) + (index / columns) as f64 * pitch;
                (f64::from(slot.x) - x).abs() <= 4.0 && (f64::from(slot.y) - y).abs() <= 8.0
            });
        #[allow(clippy::cast_possible_truncation)]
        let size = (pitch * SLOT / PITCH).round() as i32;
        regular.then_some(Self {
            slots,
            columns,
            size,
        })
    }

    /// Whether the picture shows this grid at exactly this place.
    fn is_in(&self, image: &ScreenImage) -> bool {
        let Some(step) = coarse_step(image.game()) else {
            return false;
        };
        let edge = self.size;
        let ends = |of: fn(&Point) -> i32| {
            let all = || self.slots.iter().map(of);
            let least = all().min().unwrap_or(0).saturating_sub(edge);
            (least, all().max().unwrap_or(0).saturating_add(edge))
        };
        let area = cut(image, ends(|slot| slot.x), ends(|slot| slot.y));
        if area.width < edge || area.height < edge {
            return false;
        }
        let small = Gray::new(image, area).shrink(step);
        if small.values.is_empty() {
            return false;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = (f64::from(self.size) / step).round() as usize;
        let squares = Lines::new(&small).squares(size);
        let corner = |middle: i32, start: i32| {
            (f64::from(middle) - f64::from(start) - (f64::from(self.size) - 1.0) / 2.0) / step
        };
        let slots = self.slots.iter();
        let mut ratings: Vec<f32> = slots
            .map(|slot| {
                let (x, y) = (corner(slot.x, area.x), corner(slot.y, area.y));
                #[allow(clippy::cast_possible_truncation)]
                squares.at(x.round() as i64, y.round() as i64)
            })
            .collect();
        better_part(&mut ratings) >= KNOWN_MIN && self.is_light(image)
    }
}

/// The average of the better three quarters, since some can be covered or empty.
fn better_part(ratings: &mut [f32]) -> f32 {
    ratings.sort_by(|a, b| b.total_cmp(a));
    let count = (ratings.len() * 3).div_ceil(4).max(1);
    ratings.iter().take(count).sum::<f32>() / count as f32
}

/// The part of the picture between these edges.
fn cut(image: &ScreenImage, x: (i32, i32), y: (i32, i32)) -> Area {
    let whole = image.area();
    let part = |(from, to): (i32, i32), start: i32, size: i32| {
        let end = start.saturating_add(size);
        let from = from.clamp(start, end);
        (from, to.clamp(from, end) - from)
    };
    let (x, width) = part(x, whole.x, whole.width);
    let (y, height) = part(y, whole.y, whole.height);
    Area {
        x,
        y,
        width,
        height,
    }
}

/// How many slots a grid has.
struct Shape {
    columns: usize,
    /// Slots up to the last one that can be seen.
    count: usize,
    /// How many of those can be seen, and how many clearly.
    seen: usize,
    clear: usize,
    /// Average rating of the clear ones.
    match_: f32,
}

impl Shape {
    /// Why this is not the loadout page after all.
    fn problem(&self) -> Option<&'static str> {
        let rows = self.count.div_ceil(self.columns);
        if self.seen < MIN_SEEN || self.clear < MIN_CLEAR {
            Some("too few squares, the page needs at least 6")
        } else if self.columns < 2 || rows < 2 {
            Some("only one row or column")
        } else if self.columns > MAX_COLUMNS || self.count > SLOT_COUNT {
            Some("too many squares")
        } else if self.columns == GUN_COLUMNS && rows <= GUN_ROWS {
            Some("so few in 3 columns may be guns")
        } else if 4 * self.seen < 3 * self.count {
            Some("too many gaps")
        } else if self.match_ < GRID_MIN {
            Some("too unclear")
        } else {
            None
        }
    }
}

/// A grid measured on the full picture, in its pixels.
struct Fit {
    /// Middle of the first slot.
    x: f64,
    y: f64,
    pitch: f64,
    columns: i32,
    rows: i32,
}

impl Fit {
    /// `line` is what counts as a line.
    fn new(image: &ScreenImage, lattice: &Lattice, step: f64, line: f32) -> Option<Self> {
        let (left, top, guess) = lattice.regress()?;
        let (left, top, guess) = (left * step, top * step, guess * step);
        // Only the part with the grid.
        let whole = image.area();
        let around = |start: i32, first: f64, count: i32| {
            #[allow(clippy::cast_possible_truncation)]
            let pixel = |place: f64| start.saturating_add(place as i32);
            let half = guess / 2.0;
            (
                pixel(first - half),
                pixel(first + f64::from(count) * guess + half),
            )
        };
        let area = cut(
            image,
            around(whole.x, left, lattice.columns),
            around(whole.y, top, lattice.rows),
        );
        let picture = Gray::new(image, area);
        let offset = (f64::from(area.x - whole.x), f64::from(area.y - whole.y));
        let (left, top) = (left - offset.0, top - offset.1);
        if picture.values.is_empty() {
            return None;
        }
        let slot = guess * SLOT / PITCH;
        let numbers = |end: i32, of: fn(&Cell) -> i32| -> Vec<f64> {
            let there = |number: &i32| lattice.cells.iter().any(|cell| of(cell) == *number);
            (0..end).filter(there).map(f64::from).collect()
        };
        let columns = numbers(lattice.columns, |cell| cell.column);
        let rows = numbers(lattice.rows, |cell| cell.row);

        // Strong lines inside the slots must not count for more than the frames.
        let edges = |along_x: bool| {
            let mut edges = picture.edges(along_x);
            for edge in &mut edges {
                *edge = edge.min(line * 3.0);
            }
            edges
        };
        // The part of a slot's side without the corners.
        let part = |start: f64, end: usize| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let at = |place: f64| (place.max(0.0) as usize).min(end);
            at(start + slot * 0.12)..at(start + slot * 0.88)
        };
        let (width, height) = (picture.width, picture.height);
        let mut down = vec![0.0_f32; height];
        for (sum, row) in down.iter_mut().zip(edges(false).chunks_exact(width)) {
            for column in &columns {
                *sum += row[part(left + column * guess, width)].iter().sum::<f32>();
            }
        }
        let mut across = vec![0.0_f32; width];
        let upright = edges(true);
        for row in &rows {
            for y in part(top + row * guess, height) {
                let line = &upright[y * width..][..width];
                across.iter_mut().zip(line).for_each(|(sum, v)| *sum += v);
            }
        }
        // Both edges of a frame's line become one peak in its middle.
        let scale = guess / PITCH;
        let blur = (5.0 * scale).max(2.0);
        let (down, across) = (smooth(&down, blur), smooth(&across, blur));

        // The longer side shows the pitch better.
        let wide = lattice.columns > lattice.rows;
        let along_y = (&down, top, &rows);
        let along_x = (&across, left, &columns);
        let (long, short) = if wide {
            (along_x, along_y)
        } else {
            (along_y, along_x)
        };
        let reach = 5.0 * scale + 2.0 * step;
        let search = Search {
            start: long.1,
            reach,
            pitches: (guess * 0.985 - step, guess * 1.015 + step),
        };
        let (first, pitch) = search.run(long.0, long.2)?;
        let near = 0.3 * scale;
        let search = Search {
            start: short.1,
            reach,
            pitches: (pitch - near, pitch + near),
        };
        let (second, _) = search.run(short.0, short.2)?;
        let (x, y) = if wide {
            (first, second)
        } else {
            (second, first)
        };
        Some(Self {
            x: x + offset.0,
            y: y + offset.1,
            pitch,
            columns: lattice.columns,
            rows: lattice.rows,
        })
    }

    /// All slots of this shape, as if they had been found in the shrunk picture.
    fn lattice(&self, shape: &Shape, step: f64) -> Option<Lattice> {
        let columns = i32::try_from(shape.columns).ok()?;
        let rows = i32::try_from(shape.count.div_ceil(shape.columns)).ok()?;
        let corner = |middle: f64| (middle - (self.pitch * SLOT / PITCH - 1.0) / 2.0) / step;
        let cells = (0..rows).flat_map(|row| (0..columns).map(move |column| (column, row)));
        let cells = cells.map(|(column, row)| Cell {
            column,
            row,
            x: corner(self.x + f64::from(column) * self.pitch),
            y: corner(self.y + f64::from(row) * self.pitch),
            rating: shape.match_,
        });
        Some(Lattice {
            cells: cells.collect(),
            columns,
            rows,
        })
    }

    /// Counts the slots. Faint rows and columns next to the grid that was found
    /// belong to it as well: empty slots can be harder to see.
    fn shape(&mut self, lines: &Lines, step: f64) -> Option<Shape> {
        let slot = self.pitch * SLOT / PITCH;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let squares = lines.squares((slot / step).round() as usize);
        let (x, y, pitch) = (self.x, self.y, self.pitch);
        let rating = |column: i32, row: i32| {
            let corner = |middle: f64| (middle - (slot - 1.0) / 2.0) / step;
            squares.near(
                corner(x + f64::from(column) * pitch),
                corner(y + f64::from(row) * pitch),
            )
        };
        let (mut left, mut right, mut top, mut bottom) = (0, self.columns, 0, self.rows);
        let inside = (top..bottom).flat_map(|row| (left..right).map(move |column| (column, row)));
        let mut clear: Vec<f32> = inside.map(|(column, row)| rating(column, row)).collect();
        clear.retain(|rating| *rating >= CELL_MIN);
        // All slots look alike, so one that is much fainter is something else, or
        // empty.
        let middle = quantile(&mut clear, 0.5).max(CELL_MIN);
        let least = middle * ALIKE;
        let line = |ratings: &mut dyn Iterator<Item = f32>| {
            let (mut there, mut all, mut most) = (0, 0, 0.0_f32);
            for rating in ratings {
                all += 1;
                there += i32::from(rating >= FAINT);
                most = most.max(rating);
            }
            (all >= 3 && 4 * there >= 3 * all, most)
        };
        let row = |row: i32, left: i32, right: i32| {
            line(&mut (left..right).map(|column| rating(column, row)))
        };
        let column = |column: i32, top: i32, bottom: i32| {
            line(&mut (top..bottom).map(|row| rating(column, row)))
        };
        // One clear square is enough: the others can be covered.
        let alone = (middle * CLEAR).max(GRID_MIN);
        let belongs = |(whole, most): (bool, f32)| whole || most >= alone;
        let limit = i32::try_from(SLOT_COUNT).unwrap_or(i32::MAX);
        while right - left <= limit && belongs(column(left - 1, top, bottom)) {
            left -= 1;
        }
        while right - left <= limit && belongs(column(right, top, bottom)) {
            right += 1;
        }
        while bottom - top <= limit && belongs(row(top - 1, left, right)) {
            top -= 1;
        }
        while bottom - top <= limit
            && (belongs(row(bottom, left, right)) || rating(left, bottom) >= least)
        {
            bottom += 1;
        }
        self.x += f64::from(left) * pitch;
        self.y += f64::from(top) * pitch;

        let mut shape = Shape {
            columns: usize::try_from(right - left).ok()?,
            count: 0,
            seen: 0,
            clear: 0,
            match_: 0.0,
        };
        let mut number = 0;
        for number_of_row in top..bottom {
            let (whole, _) = row(number_of_row, left, right);
            for column in left..right {
                number += 1;
                let rating = rating(column, number_of_row);
                if rating >= least {
                    shape.clear += 1;
                    shape.match_ += rating;
                }
                // At the end of the last row there may be no slot any more.
                let there = whole && (number_of_row + 1 < bottom || rating >= CELL_MIN);
                if rating >= least || there {
                    shape.seen += 1;
                    shape.count = number;
                }
            }
        }
        shape.match_ /= shape.clear.max(1) as f32;
        (shape.count > 0).then_some(shape)
    }
}

/// Averages with weights that fall off to nothing at `reach`, slowly at first. So two
/// lines that are close together become one peak in their middle, not a flat top.
fn smooth(values: &[f32], reach: f64) -> Vec<f32> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let side = reach.ceil() as usize;
    let at = |place: usize| values.get(place).copied().unwrap_or(0.0);
    let sum = |middle: usize| {
        let mut sum = at(middle);
        for distance in 1..=side {
            #[allow(clippy::cast_possible_truncation)]
            let weight = (1.0 - (distance as f64 / reach).powi(2)).max(0.0) as f32;
            sum += (at(middle + distance) + middle.checked_sub(distance).map_or(0.0, at)) * weight;
        }
        sum
    };
    (0..values.len()).map(sum).collect()
}

/// Finds the place, frame size and pitch whose lines fit a profile best.
struct Search {
    /// Where the first slot starts, roughly, and how far off that can be.
    start: f64,
    reach: f64,
    pitches: (f64, f64),
}

impl Search {
    /// Returns the middle of the first slot, and the pitch. `numbers` are the
    /// rows or columns that were seen.
    fn run(&self, profile: &[f32], numbers: &[f64]) -> Option<(f64, f64)> {
        let at = |place: f64| {
            if place < 0.0 {
                return 0.0;
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (index, part) = (place as usize, place.fract() as f32);
            let value = |index: usize| profile.get(index).copied().unwrap_or(0.0);
            value(index) * (1.0 - part) + value(index + 1) * part
        };
        let last = numbers.last().copied().unwrap_or(1.0).max(1.0);
        // Half a pixel at the last line.
        let pitches = steps(self.pitches, 0.5 / last);
        let starts = steps((self.start - self.reach, self.start + self.reach), 0.5);
        let mut all: Vec<(f32, [f64; 2])> = Vec::new();
        for pitch in pitches {
            // Between the middles of the two lines of a frame.
            let slot = pitch * SLOT / PITCH;
            let frames = steps((slot * 0.95, slot * 1.01), 0.5);
            for start in starts.clone() {
                let sum = |from: f64| {
                    let lines = numbers.iter().map(|number| at(from + number * pitch));
                    lines.sum::<f32>()
                };
                let near = sum(start);
                for frame in frames.clone() {
                    let sum = near + sum(start + frame);
                    all.push((sum, [start + frame / 2.0, pitch]));
                }
            }
        }
        // Several places are as good as each other, so the middle of them.
        let most = all.iter().map(|fit| fit.0).fold(0.0, f32::max);
        all.retain(|fit| fit.0 >= most * 0.995);
        let count = all.len().max(1) as f64;
        let mean = |number: usize| all.iter().map(|fit| fit.1[number]).sum::<f64>() / count;
        (most > 0.0).then(|| (mean(0), mean(1)))
    }
}

fn steps((from, to): (f64, f64), step: f64) -> impl Iterator<Item = f64> + Clone {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = ((to - from) / step).max(0.0).ceil() as u32;
    (0..=count).map(move |number| from + f64::from(number) * step)
}

/// Where the slots should be, judging by the click points of a swap.
#[derive(Debug, Clone, PartialEq)]
struct Expected {
    /// Column and row of each slot to look for.
    cells: Vec<(f64, f64)>,
    /// The first slot and the pitch, if there are enough points to tell.
    first: Option<(f64, f64, f64)>,
    /// The points, each with its column and row.
    points: Vec<Place>,
}

impl Expected {
    /// `slots` are numbers from 1 with a point on the screen.
    fn new(slots: &[(u8, Point)]) -> Self {
        let places = |columns: u8| -> Vec<Place> {
            let place = |(slot, point): &(u8, Point)| {
                let index = slot.saturating_sub(1);
                let cell = (f64::from(index % columns), f64::from(index / columns));
                (cell, (f64::from(point.x), f64::from(point.y)))
            };
            slots.iter().map(place).collect()
        };
        // Average distance of the points from the best grid, in pitches.
        let off = |places: &[Place], (x, y, pitch): (f64, f64, f64)| {
            let away = places.iter().map(|((column, row), (px, py))| {
                (x + column * pitch - px)
                    .abs()
                    .max((y + row * pitch - py).abs())
            });
            away.sum::<f64>() / places.len() as f64 / pitch
        };
        let mut best: Option<(f64, u8, (f64, f64, f64))> = None;
        if slots.len() >= FEW_POINTS {
            for columns in [4, 2, 3, 5, 6] {
                let places = places(columns);
                if let Some(first) = regress(places.iter().copied()) {
                    let off = off(&places, first);
                    if off < MAX_OFF && best.is_none_or(|(least, ..)| off < 0.8 * least) {
                        best = Some((off, columns, first));
                    }
                }
            }
        }
        if let Some((_, columns, first)) = best {
            let points = places(columns);
            return Self {
                cells: points.iter().map(|(cell, _)| *cell).collect(),
                first: Some(first),
                points,
            };
        }
        // Destiny has four columns.
        let points = places(4);
        let last = points.iter().map(|((_, row), _)| *row).fold(2.0, f64::max);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = 0..=last as u8;
        Self {
            cells: rows
                .flat_map(|row| (0..4_u8).map(move |column| (f64::from(column), f64::from(row))))
                .collect(),
            first: None,
            points,
        }
    }

    /// The part of the screen to look at, for `scale` screen pixels per reference
    /// pixel.
    fn area(&self, scale: f64, image: &ScreenImage) -> Area {
        let pitch = self.first.map_or(PITCH * scale, |(.., pitch)| pitch);
        let far = |of: fn((f64, f64)) -> f64| self.cells.iter().map(|c| of(*c)).fold(0.0, f64::max);
        let (columns, rows) = (far(|cell| cell.0), far(|cell| cell.1));
        let edge = |of: fn((f64, f64)) -> f64, end: f64| {
            let least = self
                .points
                .iter()
                .map(|(cell, at)| of(*at) - of(*cell) * pitch);
            let most = self
                .points
                .iter()
                .map(|(cell, at)| of(*at) + (end - of(*cell)) * pitch);
            (
                least.fold(f64::INFINITY, f64::min) - pitch,
                most.fold(f64::NEG_INFINITY, f64::max) + pitch,
            )
        };
        let whole = image.area();
        #[allow(clippy::cast_possible_truncation)]
        let cut = |(from, to): (f64, f64), start: i32, size: i32| {
            let end = start.saturating_add(size);
            let from = (from.floor() as i32).clamp(start, end);
            (from, (to.ceil() as i32).clamp(from, end) - from)
        };
        let (x, width) = cut(edge(|at| at.0, columns), whole.x, whole.width);
        let (y, height) = cut(edge(|at| at.1, rows), whole.y, whole.height);
        Area {
            x,
            y,
            width,
            height,
        }
    }
}

/// Whether the loadout page is open, and where the slots are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Page {
    /// Exactly the slots that were known before.
    Known,
    Found(Grid),
    /// The slots cannot be told apart, but there is a grid around the points that
    /// the user captured.
    ByHand,
    /// What was seen instead, in words for the user.
    Closed(String),
}

/// Looks for the loadout page: first for the slots in `known`, then for others,
/// then around the points in `by_hand`, which may be rough. `thorough` as in
/// [`find`].
pub(crate) fn page(
    image: &ScreenImage,
    known: Option<&Grid>,
    by_hand: &[(u8, Point)],
    thorough: bool,
) -> Page {
    if known.is_some_and(|known| known.is_in(image)) {
        return Page::Known;
    }
    let look = find(image, thorough);
    if let Some(grid) = look.grid {
        return Page::Found(grid);
    }
    if near_points(image, by_hand) >= PAGE_MIN {
        return Page::ByHand;
    }
    Page::Closed(look.best)
}

/// How well the best grid around the click points fits, from 0 to 1.
fn near_points(image: &ScreenImage, slots: &[(u8, Point)]) -> f32 {
    let closed = 0.0;
    let (game, Some(step)) = (image.game(), coarse_step(image.game())) else {
        return closed;
    };
    if slots.is_empty() {
        return closed;
    }
    let expected = Expected::new(slots);
    let usual = usual_sizes(game);
    let known = expected.first.map(|(.., pitch)| pitch / PITCH);
    let area = expected.area(usual[1], image);
    if area.width < 3 || area.height < 3 {
        return closed;
    }
    let small = Gray::new(image, area).shrink(step);
    if small.values.is_empty() {
        return closed;
    }
    let lines = Lines::new(&small);

    let mut sizes: Vec<f64> = Vec::new();
    for middle in known.into_iter().chain(usual) {
        for number in 0..=2 {
            add_size(&mut sizes, middle * SIZE_STEP.powi(number));
            add_size(&mut sizes, middle / SIZE_STEP.powi(number));
        }
    }
    let mut best = 0.0_f32;
    for size in sizes {
        let (slot, pitch) = (SLOT * size / step, PITCH * size / step);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let squares = lines.squares(slot.round() as usize);
        let points: Vec<_> = expected
            .points
            .iter()
            .map(|(cell, (x, y))| {
                let shrunk = |at: f64, start: i32| (at - f64::from(start)) / step;
                (*cell, (shrunk(*x, area.x), shrunk(*y, area.y)))
            })
            .collect();
        let rating = squares.grid_near(&expected.cells, &points, pitch, slot);
        best = best.max(rating);
        if best >= PAGE_MIN {
            break;
        }
    }
    best
}

impl Squares {
    /// The best rating of a whole grid with the points inside its squares: the
    /// average of the better three quarters, since some can be covered or empty.
    fn grid_near(&self, cells: &[(f64, f64)], points: &[Place], pitch: f64, slot: f64) -> f32 {
        // How far off the grid each point says the first square's corner is.
        let corners: Vec<(f64, f64)> = points
            .iter()
            .map(|((column, row), (x, y))| {
                (
                    x - column * pitch - slot / 2.0,
                    y - row * pitch - slot / 2.0,
                )
            })
            .collect();
        let middle = |of: fn(&(f64, f64)) -> f64| {
            corners.iter().map(of).sum::<f64>() / corners.len().max(1) as f64
        };
        let (x, y) = (middle(|c| c.0), middle(|c| c.1));
        let reach = slot * 0.45;
        #[allow(clippy::cast_possible_truncation)]
        let offsets = -(reach as i32)..=reach as i32;
        let mut best = 0.0_f32;
        let mut ratings = Vec::with_capacity(cells.len());
        for dy in offsets.clone().step_by(2) {
            for dx in offsets.clone().step_by(2) {
                let (x, y) = (x + f64::from(dx), y + f64::from(dy));
                let inside = |corner: &&(f64, f64)| {
                    (corner.0 - x).abs() <= reach && (corner.1 - y).abs() <= reach
                };
                if 10 * corners.iter().filter(inside).count() < 9 * corners.len() {
                    continue;
                }
                ratings.clear();
                let place = cells
                    .iter()
                    .map(|(column, row)| self.near(x + column * pitch, y + row * pitch));
                ratings.extend(place);
                best = best.max(better_part(&mut ratings));
            }
        }
        best
    }
}

/// Work on pictures of the loadout page. Made by [`SlotFinder`] and by the swaps;
/// the app only runs it.
///
/// [`SlotFinder`]: crate::SlotFinder
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotSearch(pub(crate) Work);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Work {
    /// See whether the loadout page is open.
    Page {
        image: Arc<ScreenImage>,
        known: Option<Arc<Grid>>,
        by_hand: Vec<(u8, Point)>,
        thorough: bool,
    },
}

impl SlotSearch {
    /// Does the work. Pure calculation.
    pub fn run(&self) -> SlotsSeen {
        SlotsSeen(match &self.0 {
            Work::Page {
                image,
                known,
                by_hand,
                thorough,
            } => page(image, known.as_deref(), by_hand, *thorough),
        })
    }
}

/// The result of a [`SlotSearch`], to be sent back to the macro as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotsSeen(pub(crate) Page);

#[cfg(test)]
mod tests;
