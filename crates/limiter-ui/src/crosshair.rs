//! Crosshair drawing, shared by the overlay window and the preview.

use eframe::egui::{vec2, Color32, Context, Painter, Pos2, Rect, Vec2};
use limiter_model::{CrosshairSettings, CrosshairStyle};

use crate::images::Images;
use crate::theme::color;

/// Size of the square that fits the crosshair, in physical pixels.
pub fn extent(s: &CrosshairSettings) -> f32 {
    let size = match s.style {
        CrosshairStyle::Dot => s.size,
        CrosshairStyle::Plus => 2 * (s.size + s.gap),
        CrosshairStyle::Custom => s.image_size,
    };
    // Room for the outline and smooth edges.
    size.max(s.thickness) as f32 + 6.0
}

/// Draws the crosshair centred on `center`. Sizes are physical pixels.
/// A custom image that is missing or broken draws nothing.
pub fn paint(
    ctx: &Context,
    painter: &Painter,
    center: Pos2,
    s: &CrosshairSettings,
    images: &mut Images,
) {
    let px = 1.0 / painter.pixels_per_point();
    let fill = color(s.color).gamma_multiply(s.opacity);
    let edge = Color32::BLACK.gamma_multiply(0.8 * s.opacity);
    match s.style {
        CrosshairStyle::Dot => {
            let radius = s.size as f32 / 2.0 * px;
            if s.outline {
                painter.circle_filled(center, radius + px, edge);
            }
            painter.circle_filled(center, radius, fill);
        }
        CrosshairStyle::Plus => {
            let arms = plus_arms(s).map(|r| Rect::from_min_max(r.min * px, r.max * px));
            let offset = center.to_vec2();
            if s.outline {
                for arm in arms {
                    painter.rect_filled(arm.translate(offset).expand(px), 0.0, edge);
                }
            }
            for arm in arms {
                painter.rect_filled(arm.translate(offset), 0.0, fill);
            }
        }
        CrosshairStyle::Custom => {
            let Some(Ok(texture)) = s.image.as_ref().map(|path| images.get(ctx, path)) else {
                return;
            };
            let size = texture.resolution_vec2();
            let size = size * (s.image_size as f32 / size.max_elem().max(1.0)) * px;
            painter.image(
                texture.id(),
                Rect::from_center_size(center, size),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE.gamma_multiply(s.opacity),
            );
        }
    }
}

/// Right, left, bottom and top arm around the origin, in pixels.
fn plus_arms(s: &CrosshairSettings) -> [Rect; 4] {
    let (length, gap, half) = (s.size as f32, s.gap as f32, s.thickness as f32 / 2.0);
    let arm = |dir: Vec2| {
        let near = dir * gap;
        let far = dir * (gap + length);
        let side = vec2(dir.y.abs(), dir.x.abs()) * half;
        Rect::from_two_pos((near - side).to_pos2(), (far + side).to_pos2())
    };
    [Vec2::RIGHT, Vec2::LEFT, Vec2::DOWN, Vec2::UP].map(arm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_arms_respect_gap_size_and_thickness() {
        let s = CrosshairSettings {
            style: CrosshairStyle::Plus,
            size: 6,
            gap: 3,
            thickness: 2,
            ..Default::default()
        };
        let [right, left, down, up] = plus_arms(&s);
        assert_eq!(right.x_range(), 3.0..=9.0);
        assert_eq!(left.x_range(), -9.0..=-3.0);
        assert_eq!(right.height(), 2.0);
        assert_eq!(down.y_range(), 3.0..=9.0);
        assert_eq!(up.width(), 2.0);
        assert!(extent(&s) >= 2.0 * 9.0);
    }
}
