//! Simple line icons, drawn as vectors. All fit a box of about 16 points at
//! scale 1.

use eframe::egui::{vec2, Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use limiter_model::{Direction, ModuleGroup};

use crate::theme::semibold;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home,
    Switch,
    Swap,
    Keyboard,
    Sliders,
    Crosshair,
    Gear,
    Chart,
    Search,
    /// Shows or hides the names in the sidebar.
    Sidebar,
    Eye,
    EyeOff,
    Play,
    Help,
    Minimise,
    Close,
    ChevronDown,
    ArrowDown,
    ArrowUp,
    /// Badge icons, one per module group.
    Players,
    Relay,
    Box,
    Server,
    Pause,
}

impl Icon {
    pub fn for_group(group: ModuleGroup) -> Self {
        match group {
            ModuleGroup::P3074 => Self::Players,
            ModuleGroup::P27k => Self::Relay,
            ModuleGroup::P7500 => Self::Box,
            ModuleGroup::P30k => Self::Server,
            ModuleGroup::Game => Self::Pause,
        }
    }

    pub fn paint(self, painter: &Painter, center: Pos2, scale: f32, color: Color32) {
        painter.extend(self.shapes(painter, center, scale, color));
    }

    pub fn shapes(self, painter: &Painter, center: Pos2, scale: f32, color: Color32) -> Vec<Shape> {
        let stroke = Stroke::new(1.5 * scale, color);
        let p = |x: f32, y: f32| center + vec2(x, y) * scale;
        let line = |points: &[(f32, f32)]| {
            Shape::line(points.iter().map(|&(x, y)| p(x, y)).collect(), stroke)
        };
        let ring = |x, y, r: f32| Shape::circle_stroke(p(x, y), r * scale, stroke);
        let dot = |x, y, r: f32| Shape::circle_filled(p(x, y), r * scale, color);
        let frame = |w: f32, h: f32, r: f32| {
            Shape::rect_stroke(
                Rect::from_center_size(center, vec2(w, h) * scale),
                r * scale,
                stroke,
                StrokeKind::Middle,
            )
        };
        match self {
            Self::Search => vec![ring(-1.0, -1.0, 4.6), line(&[(2.4, 2.4), (6.0, 6.0)])],
            Self::Home => vec![line(&[
                (-2.0, 6.0),
                (-6.0, 6.0),
                (-6.0, -1.0),
                (0.0, -6.0),
                (6.0, -1.0),
                (6.0, 6.0),
                (2.0, 6.0),
                (2.0, 1.5),
                (-2.0, 1.5),
                (-2.0, 6.0),
            ])],
            Self::Switch => vec![frame(13.0, 6.0, 3.0), dot(3.5, 0.0, 1.8)],
            Self::Swap => vec![
                line(&[(-6.0, -3.0), (6.0, -3.0)]),
                line(&[(3.5, -5.5), (6.0, -3.0), (3.5, -0.5)]),
                line(&[(6.0, 3.0), (-3.0, 3.0)]),
                line(&[(-0.5, 0.5), (-3.0, 3.0), (-0.5, 5.5)]),
            ],
            Self::Keyboard => vec![
                frame(13.0, 8.0, 2.0),
                dot(-3.5, -1.2, 0.8),
                dot(0.0, -1.2, 0.8),
                dot(3.5, -1.2, 0.8),
                line(&[(-3.0, 1.8), (3.0, 1.8)]),
            ],
            Self::Sliders => vec![
                line(&[(-6.5, -4.0), (6.5, -4.0)]),
                line(&[(-6.5, 0.0), (6.5, 0.0)]),
                line(&[(-6.5, 4.0), (6.5, 4.0)]),
                dot(-2.0, -4.0, 1.7),
                dot(2.5, 0.0, 1.7),
                dot(-2.0, 4.0, 1.7),
            ],
            Self::Crosshair => vec![
                ring(0.0, 0.0, 4.3),
                line(&[(0.0, -7.2), (0.0, -2.8)]),
                line(&[(0.0, 7.2), (0.0, 2.8)]),
                line(&[(-7.2, 0.0), (-2.8, 0.0)]),
                line(&[(7.2, 0.0), (2.8, 0.0)]),
            ],
            Self::Gear => {
                let mut shapes = vec![ring(0.0, 0.0, 3.6), dot(0.0, 0.0, 1.2)];
                for i in 0..8 {
                    let dir = Vec2::angled(i as f32 * std::f32::consts::TAU / 8.0);
                    shapes.push(line(&[
                        (dir.x * 4.0, dir.y * 4.0),
                        (dir.x * 6.8, dir.y * 6.8),
                    ]));
                }
                shapes
            }
            Self::Chart => vec![line(&[
                (-6.5, 1.0),
                (-3.5, 1.0),
                (-1.5, -5.0),
                (1.5, 5.0),
                (3.5, 1.0),
                (6.5, 1.0),
            ])],
            Self::Sidebar => vec![frame(13.0, 11.0, 2.0), line(&[(-2.0, -5.5), (-2.0, 5.5)])],
            Self::Eye | Self::EyeOff => {
                let lid = |sign: f32| {
                    let points = (0..=12)
                        .map(|i| {
                            let t = i as f32 / 12.0;
                            let x = -6.5 + 13.0 * t;
                            p(x, sign * 4.4 * (std::f32::consts::PI * t).sin())
                        })
                        .collect();
                    Shape::line(points, stroke)
                };
                let mut shapes = vec![lid(1.0), lid(-1.0), dot(0.0, 0.0, 1.9)];
                if self == Self::EyeOff {
                    shapes.push(line(&[(-5.5, 5.5), (5.5, -5.5)]));
                }
                shapes
            }
            Self::Play => vec![Shape::closed_line(
                vec![p(-3.5, -4.5), p(4.5, 0.0), p(-3.5, 4.5)],
                stroke,
            )],
            Self::Help => {
                let galley = painter.layout_no_wrap("?".to_owned(), semibold(9.0 * scale), color);
                let pos = Align2::CENTER_CENTER.anchor_size(center, galley.size()).min;
                vec![ring(0.0, 0.0, 5.0), Shape::galley(pos, galley, color)]
            }
            Self::Minimise => vec![line(&[(-4.5, 0.0), (4.5, 0.0)])],
            Self::Close => vec![
                line(&[(-3.8, -3.8), (3.8, 3.8)]),
                line(&[(-3.8, 3.8), (3.8, -3.8)]),
            ],
            Self::ChevronDown => vec![line(&[(-3.0, -1.5), (0.0, 1.5), (3.0, -1.5)])],
            Self::ArrowDown => vec![
                line(&[(0.0, -4.0), (0.0, 4.0)]),
                line(&[(-3.0, 1.0), (0.0, 4.0), (3.0, 1.0)]),
            ],
            Self::ArrowUp => vec![
                line(&[(0.0, 4.0), (0.0, -4.0)]),
                line(&[(-3.0, -1.0), (0.0, -4.0), (3.0, -1.0)]),
            ],
            Self::Players => vec![
                dot(-3.0, -3.0, 2.0),
                dot(3.0, -3.0, 2.0),
                line(&[(-6.0, 4.0), (-4.5, 1.0), (-1.5, 1.0), (0.0, 4.0)]),
                line(&[(0.0, 4.0), (1.5, 1.0), (4.5, 1.0), (6.0, 4.0)]),
            ],
            Self::Relay => vec![
                dot(-5.0, 3.5, 1.8),
                dot(5.0, 3.5, 1.8),
                dot(0.0, -4.5, 1.8),
                Shape::closed_line(vec![p(-5.0, 3.5), p(5.0, 3.5), p(0.0, -4.5)], stroke),
            ],
            Self::Box => vec![
                frame(11.0, 10.0, 1.5),
                line(&[(-5.5, -1.0), (5.5, -1.0)]),
                line(&[(-1.5, 1.5), (1.5, 1.5)]),
            ],
            Self::Server => vec![
                frame(12.0, 10.0, 1.5),
                line(&[(-6.0, 0.0), (6.0, 0.0)]),
                dot(-3.5, -2.5, 0.9),
                dot(-3.5, 2.5, 0.9),
            ],
            Self::Pause => vec![
                line(&[(-2.5, -4.5), (-2.5, 4.5)]),
                line(&[(2.5, -4.5), (2.5, 4.5)]),
            ],
        }
    }
}

/// Arrows for a traffic direction, laid out left to right in 8-point cells.
pub fn direction_arrows(direction: Direction) -> &'static [Icon] {
    match direction {
        Direction::Download => &[Icon::ArrowDown],
        Direction::Upload => &[Icon::ArrowUp],
        Direction::Both => &[Icon::ArrowDown, Icon::ArrowUp],
        Direction::None => &[],
    }
}
