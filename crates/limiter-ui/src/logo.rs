//! The logo: a low-poly sphere, light on one side and dark on the other. It has
//! its own colours, whatever the accent colour is.

use std::sync::Arc;

use eframe::egui::{pos2, Color32, IconData, Painter, Pos2, Shape, Stroke};

/// A triangle: its corners, its colour, and for dark ones the colour of the edge
/// inside it. Colours are 0xRRGGBB.
type Facet = ([[f32; 2]; 3], u32, Option<u32>);

/// The simple version, for less than 64 points, as in `assets/logo-small.svg`. In
/// the order to draw them, on a sphere with radius 1 around 0, 0. Y points down.
#[rustfmt::skip]
const FACETS: [Facet; 8] = [
    ([[-0.6911, 0.7228], [-0.8321, -0.1769], [-0.1093, 0.5142]], 0x42A0D2, None),
    ([[-0.6911, 0.7228], [-0.1093, 0.5142], [0.3374, 0.9414]], 0x25184D, Some(0x5A41B4)),
    ([[0.3374, 0.9414], [-0.1093, 0.5142], [0.8321, 0.1769]], 0x211645, Some(0x5A41B4)),
    ([[-0.1093, 0.5142], [-0.8321, -0.1769], [0.1093, -0.5142]], 0x629CFE, None),
    ([[0.6911, -0.7228], [0.8321, 0.1769], [0.1093, -0.5142]], 0x49319E, Some(0x555BCE)),
    ([[0.6911, -0.7228], [0.1093, -0.5142], [-0.3374, -0.9414]], 0xF85DA5, None),
    ([[0.1093, -0.5142], [0.8321, 0.1769], [-0.1093, 0.5142]], 0x563AB8, Some(0x5461D4)),
    ([[-0.3374, -0.9414], [0.1093, -0.5142], [-0.8321, -0.1769]], 0xEEEDFF, None),
];
/// Middle and half the side of the square that it fills, with a small margin.
const CENTER: [f32; 2] = [0.0175, 0.0188];
const HALF: f32 = 0.9688;
/// How much smaller each facet is than its corners say, on every side.
const GAP: f32 = 0.0241;

/// Draws it into a square with this side.
pub fn paint(painter: &Painter, center: Pos2, size: f32) {
    let scale = size / 2.0 / HALF;
    let fill = |corners: [[f32; 2]; 3], rgb: u32| {
        let at = |[x, y]: [f32; 2]| center + scale * (pos2(x, y) - Pos2::from(CENTER));
        let [_, r, g, b] = rgb.to_be_bytes();
        let color = Color32::from_rgb(r, g, b);
        Shape::convex_polygon(corners.map(at).to_vec(), color, Stroke::NONE)
    };
    for (corners, color, edge) in FACETS {
        painter.extend(edge.map(|edge| fill(corners, edge)));
        painter.add(fill(smaller(corners), color));
    }
}

/// Moves the sides of a triangle inwards by [`GAP`].
fn smaller([a, b, c]: [[f32; 2]; 3]) -> [[f32; 2]; 3] {
    let length = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
    let (la, lb, lc) = (length(b, c), length(c, a), length(a, b));
    let around = la + lb + lc;
    let middle = [0, 1].map(|i| (la * a[i] + lb * b[i] + lc * c[i]) / around);
    let double_area = ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs();
    let keep = 1.0 - GAP * around / double_area;
    [a, b, c].map(|p| [0, 1].map(|i| middle[i] + (p[i] - middle[i]) * keep))
}

/// For the taskbar and Alt+Tab, where the windows that show up there get it from
/// the main window. eframe makes it smaller, so it is the simple version.
pub fn window_icon() -> Arc<IconData> {
    let file = include_bytes!("../../../assets/window-icon.png");
    // Without it the window only has a plain icon.
    Arc::new(eframe::icon_data::from_png_bytes(file).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_icon_can_be_read() {
        assert_eq!(window_icon().width, 128);
    }
}
