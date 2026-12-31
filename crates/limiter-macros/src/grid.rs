//! Finds the loadout slots in pictures of the loadout page.
//!
//! The slots are squares of 117 reference pixels, 128 apart, in two columns. No
//! picture of the game is needed for that: the search looks for the lines of
//! such a grid.
//!
//! 1. Both pictures, from before and after the page opened, are shrunk to one
//!    pixel per 2 reference pixels. Only lines that are new count. How strong a
//!    line must be depends on the contrast and noise of the picture.
//! 2. For each size, every place is rated by how much of the four sides of a
//!    square is there. Pairs of squares side by side are then chained downwards.
//! 3. The best chain is measured on the full picture, along all its lines at
//!    once.

use std::sync::Arc;

use crate::guns::shares;
use crate::image::{Scale, ScreenImage};
use crate::types::Point;

/// Size of a slot and distance between two, in reference pixels.
const SLOT: f64 = 117.0;
const PITCH: f64 = 128.0;
/// Interface sizes, compared to the usual one.
const SMALLEST: f64 = 0.62;
const LARGEST: f64 = 1.58;
/// Factor between two sizes that are tried.
const SIZE_STEP: f64 = 1.022;
/// Reference pixels per pixel of the shrunk picture.
const COARSE: f64 = 2.0;

const MAX_ROWS: usize = 10;
/// Fewer rows could be something else.
const MIN_ROWS: usize = 3;
/// A square counts from this much of its sides.
const CELL_MIN: f32 = 0.45;
/// Slots of one grid have at least this share of the middle one's rating.
const ALIKE: f32 = 0.7;
/// What the squares of a grid need on average.
const GRID_MIN: f32 = 0.55;
/// Only what is above this counts, or many poor squares would beat a few good
/// ones.
const WEAK: f32 = 0.4;
/// What a missing row costs.
const HOLE: f32 = 0.4;

/// Grey values, row by row.
struct Gray {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Gray {
    fn new(image: &ScreenImage) -> Self {
        let side = |side: i32| usize::try_from(side).unwrap_or(0);
        let pixels = image.rgb().as_chunks::<3>().0.iter();
        let gray = pixels
            .map(|[r, g, b]| f32::from(*r) * 0.299 + f32::from(*g) * 0.587 + f32::from(*b) * 0.114);
        Self {
            width: side(image.area().width),
            height: side(image.area().height),
            values: gray.collect(),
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
    /// The lines of `after` that are not in `before`.
    fn new(before: &Gray, after: &Gray) -> Self {
        let (width, height) = (after.width, after.height);
        let new = |along_x: bool| {
            let mut edges = after.edges(along_x);
            for (new, old) in edges.iter_mut().zip(before.edges(along_x)) {
                *new = (*new - old).max(0.0);
            }
            edges
        };
        let (across, down) = (new(true), new(false));
        let both = across.iter().chain(&down);
        let mut some: Vec<f32> = both.step_by(7).copied().collect();
        let noise = quantile(&mut some, 0.5);
        let full = (after.contrast() * 0.05).max(noise * 3.0).max(2.0);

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

/// How much of a square there is at each place.
#[derive(Default)]
struct Squares {
    columns: usize,
    rows: usize,
    ratings: Vec<f32>,
}

impl Squares {
    /// The best rating within a pixel.
    fn near(&self, x: f64, y: f64) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (x.round() as i64, y.round() as i64);
        let place = |at: i64, end: usize| usize::try_from(at).ok().filter(|at| *at < end);
        let mut best = 0.0_f32;
        for y in (y - 1..=y + 1).filter_map(|y| place(y, self.rows)) {
            for x in (x - 1..=x + 1).filter_map(|x| place(x, self.columns)) {
                best = best.max(self.ratings[y * self.columns + x]);
            }
        }
        best
    }

    /// The best chain of pairs, one below the other.
    fn chain(&self, pitch: f64) -> Option<Chain> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (step, double) = (pitch.round() as usize, (2.0 * pitch).round() as usize);
        let ends = self.columns.checked_sub(step + 1)?;
        let mut pairs: Vec<Pair> = Vec::new();
        // Where each row of the picture starts in `pairs`.
        let mut starts = Vec::with_capacity(self.rows + 1);
        for y in 0..self.rows {
            starts.push(pairs.len());
            let row = &self.ratings[y * self.columns..][..self.columns];
            for (x, left) in row[..ends].iter().enumerate() {
                if *left < CELL_MIN {
                    continue;
                }
                let right = row[x + step - 1..=x + step + 1].iter();
                let right = right.copied().fold(0.0, f32::max);
                if right >= CELL_MIN {
                    let total = left + right - 2.0 * WEAK;
                    let next = None;
                    pairs.push(Pair { x, y, total, next });
                }
            }
        }
        starts.push(pairs.len());
        for index in (0..pairs.len()).rev() {
            let Pair { x, y, .. } = pairs[index];
            let mut best = (0.0, None);
            for (step, cost) in [(step, 0.0), (double, HOLE)] {
                for y in (y + step - 2..=y + step + 2).filter(|y| *y < self.rows) {
                    let row = &pairs[starts[y]..starts[y + 1]];
                    let first = row.partition_point(|pair| pair.x + 1 < x);
                    let near = row[first..].iter().take_while(|pair| pair.x <= x + 1);
                    for (offset, pair) in near.enumerate() {
                        if pair.total - cost > best.0 {
                            best = (pair.total - cost, Some(starts[y] + first + offset));
                        }
                    }
                }
            }
            pairs[index].total += best.0;
            pairs[index].next = best.1;
        }
        let first = pairs.iter().max_by(|a, b| a.total.total_cmp(&b.total))?;
        let mut places = Vec::new();
        let mut pair = Some(first);
        while let Some(Pair { x, y, next, .. }) = pair {
            places.push((*x as f64, *y as f64));
            pair = next.map(|next| &pairs[next]);
        }
        Some(Chain {
            total: first.total,
            places,
        })
    }
}

/// Two squares side by side.
struct Pair {
    x: usize,
    y: usize,
    /// Ratings of this pair and the best chain below it.
    total: f32,
    next: Option<usize>,
}

struct Chain {
    total: f32,
    /// Top left corners of the left squares, from the top down.
    places: Vec<(f64, f64)>,
}

/// The slots found in one picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grid {
    /// Middle of each slot on the screen, left to right, then down.
    pub slots: Vec<Point>,
    /// Width and height of a slot.
    pub size: i32,
    /// A pixel that shows that the page is open.
    pub mark: Option<Point>,
}

impl Grid {
    /// Whether both show the same slots, within 2 pixels.
    pub fn agrees(&self, other: &Grid) -> bool {
        let near = |a: &Point, b: &Point| a.x.abs_diff(b.x) <= 2 && a.y.abs_diff(b.y) <= 2;
        let mut pairs = self.slots.iter().zip(&other.slots);
        self.slots.len() == other.slots.len() && pairs.all(|(a, b)| near(a, b))
    }
}

/// Looks for the loadout slots in `after`.
pub(crate) fn find(before: &ScreenImage, after: &ScreenImage) -> Option<Grid> {
    if before.area() != after.area() || before.game() != after.game() {
        return None;
    }
    let factor = Scale::of(after.game())?.factor;
    let step = (COARSE * factor).max(1.0);
    let full = Gray::new(after);
    let small = full.shrink(step);
    if small.values.is_empty() {
        return None;
    }
    let lines = Lines::new(&Gray::new(before).shrink(step), &small);

    // In pixels of the shrunk picture.
    let unit = factor / step;
    let mut best: Option<(f64, Chain)> = None;
    let mut size = SMALLEST;
    while size < LARGEST * SIZE_STEP {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let slot = (SLOT * unit * size).round() as usize;
        if let Some(chain) = lines.squares(slot).chain(PITCH * unit * size) {
            if best.as_ref().is_none_or(|(_, b)| chain.total > b.total) {
                best = Some((size, chain));
            }
        }
        size *= SIZE_STEP;
    }
    let (size, chain) = best?;
    let mut fit = Fit::new(&full, &chain, step, factor * size, lines.full)?;
    let count = fit.count(&lines, step)?;
    let area = after.area();
    #[allow(clippy::cast_possible_truncation)]
    let place = |index: usize| Point {
        x: area.x + (fit.x + fit.pitch * (index % 2) as f64).round() as i32,
        y: area.y + (fit.y + fit.pitch * (index / 2) as f64).round() as i32,
    };
    #[allow(clippy::cast_possible_truncation)]
    let slot = (fit.pitch * SLOT / PITCH).round() as i32;
    Some(Grid {
        slots: (0..count).map(place).collect(),
        size: slot,
        mark: fit.mark(before, after),
    })
}

/// A grid measured on the full picture, in its pixels.
struct Fit {
    /// Middle of the first slot.
    x: f64,
    y: f64,
    pitch: f64,
}

impl Fit {
    /// `scale` is pixels per reference pixel at this interface size, `line` what
    /// counts as a line.
    fn new(picture: &Gray, chain: &Chain, step: f64, scale: f64, line: f32) -> Option<Self> {
        let (first, last) = (chain.places.first()?.1, chain.places.last()?.1);
        let guess = PITCH * scale;
        let number = |y: f64| ((y - first) * step / guess).round();
        let rows: Vec<f64> = chain.places.iter().map(|(_, y)| number(*y)).collect();
        if number(last) < 1.0 {
            return None;
        }
        let guess = (last - first) * step / number(last);
        let mut left: Vec<f64> = chain.places.iter().map(|(x, _)| *x).collect();
        left.sort_by(f64::total_cmp);
        let (left, top) = (left[left.len() / 2] * step, first * step);
        let slot = guess * SLOT / PITCH;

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
            for column in [left, left + guess] {
                *sum += row[part(column, width)].iter().sum::<f32>();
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
        let blur = (4.0 * scale).max(2.0);
        let (down, across) = (smooth(&down, blur), smooth(&across, blur));

        let search = Search {
            start: top,
            reach: 5.0 * scale + 2.0 * step,
            // Rows of the chain can each be a pixel off.
            pitches: (guess * 0.985 - step, guess * 1.015 + step),
        };
        let (y, pitch) = search.run(&down, &rows)?;
        let near = 0.3 * scale;
        let search = Search {
            start: left,
            pitches: (pitch - near, pitch + near),
            ..search
        };
        let (x, _) = search.run(&across, &[0.0, 1.0])?;
        Some(Self { x, y, pitch })
    }

    /// Moves to the first row that is really there and returns how many slots
    /// there are, up to the last one that can be seen. `None` if this is not the
    /// loadout page after all.
    fn count(&mut self, lines: &Lines, step: f64) -> Option<usize> {
        let slot = self.pitch * SLOT / PITCH;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let squares = lines.squares((slot / step).round() as usize);
        let rating = |column: f64, row: usize| {
            let corner = |middle: f64| (middle - (slot - 1.0) / 2.0) / step;
            squares.near(
                corner(self.x + column * self.pitch),
                corner(self.y + row as f64 * self.pitch),
            )
        };
        let mut ratings: Vec<f32> = (0..4 * MAX_ROWS)
            .map(|index| rating((index % 2) as f64, index / 2))
            .collect();
        // All slots look alike, so one that is much fainter is something else.
        let mut clear = ratings.clone();
        clear.retain(|rating| *rating >= CELL_MIN);
        let least = quantile(&mut clear, 0.5) * ALIKE;
        // The title can pass for a first row.
        let first = ratings.iter().position(|r| *r >= least)? / 2;
        ratings.drain(..2 * first);
        let longer = ratings
            .iter()
            .skip(2 * MAX_ROWS)
            .take(2)
            .all(|r| *r >= least);
        ratings.truncate(2 * MAX_ROWS);
        let count = ratings.iter().rposition(|r| *r >= least)? + 1;
        let rows = count.div_ceil(2);
        let present = ratings[..count].iter().filter(|r| **r >= least);
        let (seen, sum) = present.fold((0_usize, 0.0), |(n, sum), r| (n + 1, sum + r));
        let good = sum >= GRID_MIN * seen as f32;
        // A third column or more rows: a different kind of page.
        let beside = [-1.0, 2.0].into_iter().any(|column| {
            let there = (first..first + rows).filter(|row| rating(column, *row) >= CELL_MIN);
            2 * there.count() >= rows
        });
        let whole = rows >= MIN_ROWS && 4 * seen >= 3 * count;
        self.y += first as f64 * self.pitch;
        (good && whole && !beside && !longer).then_some(count)
    }

    /// A pixel of the title above the slots: bright now, dark before.
    fn mark(&self, before: &ScreenImage, after: &ScreenImage) -> Option<Point> {
        const BRIGHT: u8 = 200;
        const DARK: u8 = 144;
        let area = after.area();
        if area.width < 3 || area.height < 3 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        let edge = |value: f64, end: i32| (value.round() as i32).clamp(1, end - 1);
        let columns =
            edge(self.x - self.pitch, area.width)..edge(self.x + 2.5 * self.pitch, area.width);
        let top = self.y - self.pitch * SLOT / PITCH / 2.0;
        let rows =
            edge(top - 1.2 * self.pitch, area.height)..edge(top - 0.05 * self.pitch, area.height);
        // The darkest and the brightest channel.
        let pixel = |image: &ScreenImage, x: i32, y: i32| {
            let at = usize::try_from((y * area.width + x) * 3).unwrap_or(0);
            let rgb = &image.rgb()[at..at + 3];
            let (low, high) = (rgb[0].min(rgb[1]), rgb[0].max(rgb[1]));
            (low.min(rgb[2]), high.max(rgb[2]))
        };
        let mut best: Option<(u8, Point)> = None;
        for y in rows {
            for x in columns.clone() {
                let least = best.map_or(BRIGHT, |(level, _)| level.saturating_add(1));
                if pixel(after, x, y).0 < least {
                    continue;
                }
                let (mut now, mut old) = (u8::MAX, 0);
                for (x, y) in (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (x, y))) {
                    now = now.min(pixel(after, x, y).0);
                    old = old.max(pixel(before, x, y).1);
                }
                if now >= least && old < DARK {
                    let (x, y) = (area.x + x, area.y + y);
                    best = Some((now, Point { x, y }));
                }
            }
        }
        best.map(|(_, point)| point)
    }
}

/// Averages with weights that fall off evenly to nothing at `reach`.
fn smooth(values: &[f32], reach: f64) -> Vec<f32> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let side = reach.ceil() as usize;
    let at = |place: usize| values.get(place).copied().unwrap_or(0.0);
    let sum = |middle: usize| {
        let mut sum = at(middle);
        for distance in 1..=side {
            #[allow(clippy::cast_possible_truncation)]
            let weight = (1.0 - distance as f64 / reach).max(0.0) as f32;
            sum += (at(middle + distance) + middle.checked_sub(distance).map_or(0.0, at)) * weight;
        }
        sum
    };
    (0..values.len()).map(sum).collect()
}

/// Finds the place, frame size and pitch whose lines fit a profile best.
#[derive(Clone, Copy)]
struct Search {
    /// Where the first slot starts, roughly.
    start: f64,
    /// How far off `start` can be.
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
        let mut best: Option<(f32, f64, f64)> = None;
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
                    if best.is_none_or(|(most, ..)| sum > most) {
                        best = Some((sum, start + frame / 2.0, pitch));
                    }
                }
            }
        }
        best.map(|(_, middle, pitch)| (middle, pitch))
    }
}

fn steps((from, to): (f64, f64), step: f64) -> impl Iterator<Item = f64> + Clone {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = ((to - from) / step).max(0.0).ceil() as u32;
    (0..=count).map(move |number| from + f64::from(number) * step)
}

/// Which slot the mouse is on, judging by the frames that lit up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lit {
    /// The one that was asked about.
    Own,
    /// Another one, counted from 0.
    Other(usize),
    Nothing,
}

/// Compares the frames of the slots with how they look without the mouse.
/// `calm` are two such pictures; what changes between them is not the mouse.
pub(crate) fn lit(calm: &[Arc<ScreenImage>; 2], now: &ScreenImage, grid: &Grid, own: usize) -> Lit {
    let [first, second] = calm;
    let same = |image: &ScreenImage| image.area() == now.area() && image.game() == now.game();
    if !same(first) || !same(second) {
        return Lit::Nothing;
    }
    let changes = grid.slots.iter().map(|slot| {
        let movement = brighter(first, second, *slot, grid.size);
        let change = brighter(second, now, *slot, grid.size);
        (change, 3.0 * movement.abs() + 2.0)
    });
    let most = changes
        .enumerate()
        .filter(|(_, (change, least))| change >= least)
        .max_by(|(_, (a, _)), (_, (b, _))| a.total_cmp(b));
    match most {
        Some((index, _)) if index == own => Lit::Own,
        Some((index, _)) => Lit::Other(index),
        None => Lit::Nothing,
    }
}

/// How much brighter the frame of a slot became on average.
fn brighter(from: &ScreenImage, to: &ScreenImage, slot: Point, size: i32) -> f64 {
    let area = to.area();
    // From 4.5 % outside the edge to 5 % inside.
    let outer = size / 2 + (size * 45 + 500) / 1000;
    let inner = size / 2 - (size * 50 + 500) / 1000;
    let level =
        |rgb: &[u8]| 299 * i64::from(rgb[0]) + 587 * i64::from(rgb[1]) + 114 * i64::from(rgb[2]);
    let (mut sum, mut count) = (0_i64, 0_u32);
    for dy in -outer..=outer {
        let y = slot.y - area.y + dy;
        if !(0..area.height).contains(&y) {
            continue;
        }
        for dx in -outer..=outer {
            let x = slot.x - area.x + dx;
            if dx.abs().max(dy.abs()) < inner || !(0..area.width).contains(&x) {
                continue;
            }
            let at = usize::try_from((y * area.width + x) * 3).unwrap_or(0);
            sum += level(&to.rgb()[at..at + 3]) - level(&from.rgb()[at..at + 3]);
            count += 1;
        }
    }
    sum as f64 / 1000.0 / f64::from(count.max(1))
}

/// Work on pictures of the loadout page. Made by [`SlotFinder`]; the app only
/// runs it.
///
/// [`SlotFinder`]: crate::SlotFinder
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotSearch(pub(crate) Work);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Work {
    /// Look for the slots.
    Slots {
        before: Arc<ScreenImage>,
        after: Arc<ScreenImage>,
    },
    /// See whether the slot with the mouse on it lit up.
    Hover {
        calm: [Arc<ScreenImage>; 2],
        now: Arc<ScreenImage>,
        grid: Arc<Grid>,
        slot: usize,
    },
}

impl SlotSearch {
    /// Does the work. Pure calculation.
    pub fn run(&self) -> SlotsSeen {
        SlotsSeen(match &self.0 {
            Work::Slots { before, after } => Seen::Slots(find(before, after)),
            Work::Hover {
                calm,
                now,
                grid,
                slot,
            } => Seen::Hover(lit(calm, now, grid, *slot)),
        })
    }
}

/// The result of a [`SlotSearch`], to be sent back to the macro as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotsSeen(pub(crate) Seen);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seen {
    Slots(Option<Grid>),
    Hover(Lit),
}

#[cfg(test)]
mod tests;
