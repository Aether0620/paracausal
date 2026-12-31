//! BobLimt's default loadout click points, read from its binary.

use crate::types::Point;

/// Left column, right column and the six rows of loadouts 1-12. Loadouts run
/// left to right, then down.
type Grid = ([i32; 2], [i32; 6]);

const FULL_HD: Grid = ([140, 240], [340, 440, 530, 630, 730, 830]);
const WUXGA: Grid = ([140, 240], [450, 560, 650, 750, 850, 950]);

/// Where loadouts 1-12 are for a screen size, as BobLimt assumes it. Loadouts
/// 13-20 have no known default and must be captured. `None` for an empty screen.
pub fn default_slot_points(width: i32, height: i32) -> Option<[Point; 12]> {
    if width < 1 || height < 1 {
        return None;
    }
    let grid = match (width, height) {
        (1920, 1080) => FULL_HD,
        (1920, 1200) => WUXGA,
        (2560, 1440) => ([190, 320], [450, 570, 690, 810, 950, 1070]),
        (2560, 1080) => ([460, 560], [340, 440, 530, 630, 730, 830]),
        (3840, 2160) => ([380, 640], [900, 1140, 1380, 1620, 1900, 2140]),
        (1680, 1050) => ([125, 210], [395, 475, 555, 635, 715, 795]),
        (1600, 900) => ([116, 216], [283, 383, 473, 573, 673, 773]),
        (1280, 1024) => ([95, 160], [520, 590, 660, 720, 785, 823]),
        (1280, 720) => ([95, 160], [225, 285, 345, 405, 475, 535]),
        _ => return Some(points(scaled(width, height))),
    };
    Some(points(grid))
}

/// Other sizes: wide ones scale with the height around a centred 16:9 area, the
/// rest with the width.
fn scaled(width: i32, height: i32) -> Grid {
    let wide = i64::from(height) * 16 < i64::from(width) * 10;
    let (grid, factor, left) = if wide {
        let used = i64::from(height) * 16 / 9;
        let left = ((i64::from(width) - used) / 2).max(0);
        (FULL_HD, f64::from(height) / 1080.0, left)
    } else {
        (WUXGA, f64::from(width) / 1920.0, 0)
    };
    let left = i32::try_from(left).unwrap_or(0);
    // In range: both factors are at most i32::MAX / 1080, and nothing in the
    // tables is above 950. The cast rounds and saturates.
    let scale = |value: i32| (f64::from(value) * factor).round() as i32;
    let (columns, rows) = grid;
    (
        columns.map(|x| scale(x).saturating_add(left)),
        rows.map(scale),
    )
}

fn points((columns, rows): Grid) -> [Point; 12] {
    std::array::from_fn(|index| Point {
        x: columns[index % 2],
        y: rows[index / 2],
    })
}
