//! Pictures of the game window, and where things are in it.

use crate::types::Point;

/// The screen size that all fixed positions are for.
pub(crate) const REFERENCE: (f64, f64) = (2560.0, 1440.0);

/// A rectangle in virtual screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Area {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
}

impl Area {
    /// The middle.
    pub fn center(self) -> Point {
        Point {
            x: self.x.saturating_add(self.width / 2),
            y: self.y.saturating_add(self.height / 2),
        }
    }

    /// Whether the two share any pixel.
    pub fn overlaps(self, other: Area) -> bool {
        let share = |a: i32, a_size: i32, b: i32, b_size: i32| {
            a < b.saturating_add(b_size) && b < a.saturating_add(a_size)
        };
        share(self.x, self.width, other.x, other.width)
            && share(self.y, self.height, other.y, other.height)
    }
}

/// Pixels per reference pixel, and where the reference screen starts in the
/// game: Destiny keeps its menu centred and 16:9.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scale {
    pub factor: f64,
    left: f64,
    top: f64,
}

impl Scale {
    /// `None` for an empty window.
    pub fn of(game: Area) -> Option<Self> {
        if game.width <= 0 || game.height <= 0 {
            return None;
        }
        let (width, height) = (f64::from(game.width), f64::from(game.height));
        let factor = (width / REFERENCE.0).min(height / REFERENCE.1);
        Some(Self {
            factor,
            left: f64::from(game.x) + (width - REFERENCE.0 * factor) / 2.0,
            top: f64::from(game.y) + (height - REFERENCE.1 * factor) / 2.0,
        })
    }

    /// Screen position of a reference position.
    pub fn place(self, x: f64, y: f64) -> (f64, f64) {
        (self.left + x * self.factor, self.top + y * self.factor)
    }
}

/// A part of the game window that a macro can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageArea {
    /// Around the equipped energy weapon, with the inventory open.
    EnergySlot,
    /// The other energy weapons and what is around them, with the mouse on the
    /// energy slot.
    EnergyGuns,
    /// Exactly the icon of the equipped energy weapon. No macro asks for it: it
    /// is what the app copies when the user saves a gun icon.
    EnergyIcon,
    /// The part of the menu where the loadouts are, from the top of the window to
    /// the bottom and from its left edge to well past them.
    Loadouts,
}

impl ImageArea {
    /// Edges in reference pixels: left, top, right, bottom.
    pub(crate) fn reference(self) -> [f64; 4] {
        match self {
            ImageArea::EnergySlot => [572.0, 572.0, 812.0, 812.0],
            ImageArea::EnergyGuns => [40.0, 260.0, 900.0, 1180.0],
            ImageArea::EnergyIcon => [628.0, 628.0, 756.0, 756.0],
            // Cut to the window. Where the slots are on a wide or tall one is not
            // known.
            ImageArea::Loadouts => [-1e6, -1e6, 1000.0, 1e6],
        }
    }

    /// The pixels to copy, for a game window that covers `game`. Never reaches
    /// outside the window. `None` if the window is too small to have any.
    pub fn area(self, game: Area) -> Option<Area> {
        let scale = Scale::of(game)?;
        let [left, top, right, bottom] = self.reference();
        let ((left, top), (right, bottom)) = (scale.place(left, top), scale.place(right, bottom));
        #[allow(clippy::cast_possible_truncation)]
        let edge = |value: f64| value.round() as i32;
        let (x, y) = (edge(left).max(game.x), edge(top).max(game.y));
        let area = Area {
            x,
            y,
            width: edge(right).min(game.x.saturating_add(game.width)) - x,
            height: edge(bottom).min(game.y.saturating_add(game.height)) - y,
        };
        (area.width > 0 && area.height > 0).then_some(area)
    }
}

/// A copy of a part of the screen.
#[derive(Clone, PartialEq, Eq)]
pub struct ScreenImage {
    area: Area,
    game: Area,
    rgb: Vec<u8>,
}

impl ScreenImage {
    /// `area` is what was copied and `game` the whole game window, both in
    /// virtual screen pixels. `rgb` has three bytes per pixel (red, green, blue),
    /// row by row from the top, without gaps. `None` if the length is not
    /// `width * height * 3`.
    pub fn new(area: Area, game: Area, rgb: Vec<u8>) -> Option<Self> {
        let size = |size: i32| usize::try_from(size).ok().filter(|size| *size > 0);
        let length = size(area.width)?
            .checked_mul(size(area.height)?)?
            .checked_mul(3)?;
        (length == rgb.len()).then_some(Self { area, game, rgb })
    }

    /// What was copied.
    pub fn area(&self) -> Area {
        self.area
    }

    /// The game window at that moment.
    pub fn game(&self) -> Area {
        self.game
    }

    /// The pixels, as in [`ScreenImage::new`].
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }
}

impl std::fmt::Debug for ScreenImage {
    /// Without the pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenImage")
            .field("area", &self.area)
            .field("game", &self.game)
            .finish_non_exhaustive()
    }
}
