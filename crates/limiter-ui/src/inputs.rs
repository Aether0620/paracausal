//! Draws the inputs overlay: the pressed keys, or a layout with the mouse.
//!
//! Like the other overlay widgets it makes shapes with the top left at the
//! origin. The caller moves them into place and applies the widget's opacity.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{
    pos2, vec2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
};
use limiter_model::{
    key_label, InputArea, InputKey, InputLayout, InputsLayout, InputsSettings, Rgb, MAX_LABEL_CHARS,
};

use crate::theme::{semibold, Accent, WidgetColors};
use crate::widgets::{elided, filled};

/// The shortest time between two repaints, for at most 60 a second.
pub const FRAME: Duration = Duration::from_micros(16_667);
/// How long a released key takes to fade.
const FADE: Duration = Duration::from_millis(120);
/// How long the wheel shows a turn.
const WHEEL: Duration = Duration::from_millis(220);
/// Without transitions, how long the dot stays where the mouse went.
const HOLD: Duration = Duration::from_millis(80);
/// The time in which the dot goes half of the way back.
const HALF_LIFE: f32 = 0.06;
/// Of the dot's room, for each count of the mouse at a sensitivity of 1.
const PAD_COUNT: f32 = 1.0 / 60.0;
/// Points for one unit of a layout, and the gap between keys.
const UNIT: f32 = 34.0;
const GAP: f32 = 4.0;
const MAX_CHIPS: usize = 10;

/// What to show now.
pub struct Input<'a> {
    /// Platform names of the keys and buttons held.
    pub down: &'a [String],
    /// Mouse movement since the last call, in its counts, right and down.
    pub movement: (i32, i32),
    /// Wheel turns since the last call, up being positive.
    pub wheel: i32,
}

/// The widget's look.
#[derive(Clone, Copy)]
pub struct Look {
    pub colors: WidgetColors,
    pub scale: f32,
}

pub struct Painted {
    pub shapes: Vec<Shape>,
    pub size: Vec2,
    /// When to draw again without new input. `None` while nothing moves.
    pub repaint: Option<Duration>,
}

#[derive(Clone)]
struct Chip {
    key: String,
    /// `None` while held.
    released: Option<Instant>,
}

/// Of the held keys, those that the inputs overlay shows with this layout.
pub fn shown_keys(layout: InputLayout, mut held: Vec<String>) -> Vec<String> {
    match layout.data() {
        Some(layout) => {
            let buttons = layout.mouse.iter().flat_map(|m| &m.buttons);
            let keys: Vec<_> = layout.keys.iter().chain(buttons).collect();
            held.retain(|name| keys.iter().any(|key| key.key == name));
        }
        None => held.truncate(MAX_CHIPS),
    }
    held
}

/// Remembers what is fading.
#[derive(Default)]
pub struct InputsPainter {
    chips: Vec<Chip>,
    /// Keys of a layout that are held (`None`) or fading.
    keys: HashMap<&'static str, Option<Instant>>,
    /// From the middle of the pad, each from -1 to 1.
    dot: Vec2,
    moved: Option<Instant>,
    drawn: Option<Instant>,
    turned: Option<(bool, Instant)>,
}

/// How much of a press still shows, from 1 while held to 0.
fn level(released: Option<Instant>, now: Instant, over: Duration) -> f32 {
    released.map_or(1.0, |at| {
        let gone = now.saturating_duration_since(at).as_secs_f32();
        (1.0 - gone / over.as_secs_f32()).max(0.0)
    })
}

impl InputsPainter {
    /// The chips to show: the held keys, and the released ones that still fade
    /// at their old places.
    fn next_chips(&self, down: &[String], fade: bool, now: Instant) -> Vec<Chip> {
        let mut chips: Vec<Chip> = down
            .iter()
            .map(|key| Chip {
                key: key.clone(),
                released: None,
            })
            .collect();
        if fade {
            for (place, old) in self.chips.iter().enumerate() {
                let released = old.released.unwrap_or(now);
                if !down.contains(&old.key) && level(Some(released), now, FADE) > 0.0 {
                    let chip = Chip {
                        key: old.key.clone(),
                        released: Some(released),
                    };
                    chips.insert(place.min(chips.len()), chip);
                }
            }
        }
        chips.truncate(MAX_CHIPS);
        chips
    }

    pub fn paint(
        &mut self,
        painter: &Painter,
        settings: &InputsSettings,
        input: &Input<'_>,
        look: Look,
        now: Instant,
    ) -> Painted {
        let mut draw = Draw {
            painter,
            shapes: Vec::new(),
            look,
        };
        let (size, busy) = match settings.layout.data() {
            Some(layout) => (
                layout_size(layout),
                self.paint_layout(&mut draw, layout, settings, input, now),
            ),
            None => {
                self.keys.clear();
                self.chips = self.next_chips(input.down, settings.transitions, now);
                let rects = chip_rects(painter, settings, &self.chips);
                let size = rects.last().map_or(Vec2::ZERO, |r| r.max.to_vec2());
                for (chip, rect) in self.chips.iter().zip(rects) {
                    let level = level(chip.released, now, FADE);
                    draw.chip(rect, &label(settings, &chip.key, None), level);
                }
                (size, self.chips.iter().any(|c| c.released.is_some()))
            }
        };
        self.drawn = Some(now);
        Painted {
            shapes: draw.shapes,
            size: size * look.scale,
            repaint: busy.then_some(FRAME),
        }
    }

    /// Returns whether something is still changing.
    fn paint_layout(
        &mut self,
        draw: &mut Draw<'_>,
        layout: &InputsLayout,
        settings: &InputsSettings,
        input: &Input<'_>,
        now: Instant,
    ) -> bool {
        self.chips.clear();
        let mut busy = false;
        let buttons = layout.mouse.iter().flat_map(|m| &m.buttons);
        for key in layout.keys.iter().chain(buttons) {
            let down = input.down.iter().any(|name| name == key.key);
            if down {
                self.keys.insert(key.key, None);
            } else if let Some(released) = self.keys.get_mut(key.key) {
                released.get_or_insert(now);
            }
            let shown = self.keys.get(key.key).map_or(0.0, |released| {
                if down {
                    1.0
                } else if settings.transitions {
                    level(*released, now, FADE)
                } else {
                    0.0
                }
            });
            if shown <= 0.0 {
                self.keys.remove(key.key);
            }
            busy |= !down && shown > 0.0;
            draw.key(key_rect(key), &label(settings, key.key, Some(key)), shown);
        }
        let Some(mouse) = &layout.mouse else {
            return busy;
        };
        if settings.wheel {
            if input.wheel != 0 {
                self.turned = Some((input.wheel > 0, now));
            }
            let (up, level) = self.turned.map_or((true, 0.0), |(up, at)| {
                let level = level(Some(at), now, WHEEL);
                (up, level)
            });
            if level <= 0.0 {
                self.turned = None;
            }
            busy |= level > 0.0;
            let level = if settings.transitions {
                level
            } else {
                level.ceil()
            };
            draw.wheel(rect_of(mouse.wheel), up, level);
        } else {
            self.turned = None;
        }
        if settings.mouse_pad {
            self.move_dot(settings, input.movement, now);
            busy |= self.dot != Vec2::ZERO;
            draw.pad(rect_of(mouse.pad), self.dot);
        } else {
            self.dot = Vec2::ZERO;
        }
        busy
    }

    fn move_dot(&mut self, settings: &InputsSettings, movement: (i32, i32), now: Instant) {
        let by = vec2(movement.0 as f32, movement.1 as f32) * PAD_COUNT * settings.pad_sensitivity;
        if settings.transitions {
            let elapsed = self
                .drawn
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
            self.dot *= 0.5f32.powf(elapsed.as_secs_f32() / HALF_LIFE);
            self.dot += by;
        } else if movement != (0, 0) {
            self.dot = by;
        }
        if movement != (0, 0) {
            self.moved = Some(now);
        }
        let still = self
            .moved
            .is_none_or(|at| now.saturating_duration_since(at) >= HOLD);
        let home = if settings.transitions {
            self.dot.length() < 0.02
        } else {
            true
        };
        if still && home {
            self.dot = Vec2::ZERO;
        }
        if self.dot.length() > 1.0 {
            self.dot = self.dot.normalized();
        }
    }
}

/// The custom label, the layout's, or the usual one, and not too long.
fn label(settings: &InputsSettings, name: &str, key: Option<&InputKey>) -> String {
    match (settings.labels.0.get(name), key) {
        (Some(own), _) => own.chars().take(MAX_LABEL_CHARS).collect(),
        (None, Some(key)) => key.label.to_owned(),
        (None, None) => key_label(name),
    }
}

/// Unscaled places of the chips, in one row.
fn chip_rects(painter: &Painter, settings: &InputsSettings, chips: &[Chip]) -> Vec<Rect> {
    let mut x = 0.0;
    chips
        .iter()
        .map(|chip| {
            let text = label(settings, &chip.key, None);
            let galley = painter.layout_no_wrap(text, semibold(14.0), Color32::WHITE);
            let width = (galley.size().x + 20.0).max(32.0);
            let rect = Rect::from_min_size(pos2(x, 0.0), vec2(width, 32.0));
            x += width + 6.0;
            rect
        })
        .collect()
}

fn rect_of(area: InputArea) -> Rect {
    Rect::from_min_size(
        pos2(area.x, area.y) * UNIT,
        vec2(area.width, area.height) * UNIT - Vec2::splat(GAP),
    )
}

fn key_rect(key: &InputKey) -> Rect {
    rect_of(InputArea {
        x: key.x,
        y: key.y,
        width: key.width,
        height: key.height,
    })
}

/// Unscaled size of a layout. The wheel and the pad lie between the buttons,
/// so that hiding them does not move or resize the widget.
fn layout_size(layout: &InputsLayout) -> Vec2 {
    let buttons = layout.mouse.iter().flat_map(|m| &m.buttons);
    let rects = layout.keys.iter().chain(buttons).map(key_rect);
    rects.fold(Vec2::ZERO, |size, r| size.max(r.max.to_vec2()))
}

/// Collects shapes from unscaled places.
struct Draw<'a> {
    painter: &'a Painter,
    shapes: Vec<Shape>,
    look: Look,
}

impl Draw<'_> {
    fn fill(&mut self, rect: Rect, radius: f32, color: Color32) {
        let scale = self.look.scale;
        self.shapes.push(filled(rect, radius, color, scale));
    }

    fn outline(&mut self, rect: Rect, color: Color32) {
        let scale = self.look.scale;
        self.shapes.push(Shape::rect_stroke(
            rect * scale,
            8.0 * scale,
            Stroke::new(scale, color),
            StrokeKind::Inside,
        ));
    }

    fn text(&mut self, rect: Rect, text: &str, color: Color32) {
        let scale = self.look.scale;
        let font = semibold(14.0);
        let font = FontId::new(font.size * scale, font.family);
        let width = (rect.width() - 4.0) * scale;
        let galley = elided(self.painter, width, text, font, color);
        let at = rect.center() * scale - galley.size() / 2.0;
        self.shapes.push(Shape::galley(at, galley, color));
    }

    /// A key of a layout, filled as far as it is pressed.
    fn key(&mut self, rect: Rect, label: &str, level: f32) {
        let colors = self.look.colors;
        self.fill(rect, 8.0, colors.background);
        let mut text = colors.text;
        if level > 0.0 {
            self.fill(rect, 8.0, colors.highlight.gamma_multiply(level));
            if level > 0.5 {
                let c = colors.highlight;
                text = Accent::new(Rgb(c.r(), c.g(), c.b())).on_main;
            }
        }
        self.outline(rect, colors.highlight.gamma_multiply(0.6));
        self.text(rect, label, text);
    }

    /// A pressed key on its own, as the key display has always drawn it.
    fn chip(&mut self, rect: Rect, label: &str, level: f32) {
        let colors = self.look.colors;
        self.fill(rect, 8.0, colors.background.gamma_multiply(level));
        self.outline(rect, colors.highlight.gamma_multiply(0.6 * level));
        self.text(rect, label, colors.text.gamma_multiply(level));
    }

    fn wheel(&mut self, rect: Rect, up: bool, level: f32) {
        let colors = self.look.colors;
        self.fill(rect, 4.0, colors.background);
        let (c, half) = (rect.center(), 5.0);
        let tip = if up { -half } else { half } * 0.8;
        let color = if level > 0.0 {
            colors.off.lerp_to_gamma(colors.highlight, level)
        } else {
            colors.off
        };
        let points = if level > 0.0 {
            vec![
                pos2(c.x - half, c.y - tip),
                pos2(c.x, c.y + tip),
                pos2(c.x + half, c.y - tip),
            ]
        } else {
            vec![pos2(c.x - half, c.y), c, pos2(c.x + half, c.y)]
        };
        let scale = self.look.scale;
        let points: Vec<Pos2> = points.into_iter().map(|p| p * scale).collect();
        self.shapes
            .push(Shape::line(points, Stroke::new(2.0 * scale, color)));
    }

    fn pad(&mut self, rect: Rect, dot: Vec2) {
        let colors = self.look.colors;
        let scale = self.look.scale;
        self.fill(rect, 8.0, colors.background);
        self.outline(rect, colors.highlight.gamma_multiply(0.6));
        let middle = rect.center() * scale;
        let room = (rect.size().min_elem() / 2.0 - 8.0) * scale;
        let at = middle + dot * room;
        if dot != Vec2::ZERO {
            let line = Stroke::new(2.0 * scale, colors.highlight.gamma_multiply(0.5));
            self.shapes.push(Shape::line_segment([middle, at], line));
        }
        let color = if dot == Vec2::ZERO {
            colors.off
        } else {
            colors.highlight
        };
        self.shapes
            .push(Shape::circle_filled(at, 5.0 * scale, color));
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, RawInput};
    use limiter_model::Settings;

    use super::*;
    use crate::theme::install_fonts;

    fn with_painter(test: impl FnOnce(&Painter)) {
        let ctx = Context::default();
        install_fonts(&ctx);
        let mut test = Some(test);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            if let Some(test) = test.take() {
                test(ui.painter());
            }
        });
        output.textures_delta.clear();
    }

    fn look(scale: f32) -> Look {
        let o = Settings::default();
        Look {
            colors: WidgetColors::new(None, o.general.accent, o.overlay.background_color, 1.0),
            scale,
        }
    }

    fn settings(layout: InputLayout) -> InputsSettings {
        InputsSettings {
            layout,
            ..Default::default()
        }
    }

    fn held(down: &[String]) -> Input<'_> {
        Input {
            down,
            movement: (0, 0),
            wheel: 0,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn the_size_follows_what_is_shown() {
        with_painter(|painter| {
            let now = Instant::now();
            let down = vec!["W".to_owned(), "LShift".to_owned()];
            for layout in InputLayout::ALL {
                let s = settings(layout);
                let mut inputs = InputsPainter::default();
                let painted = inputs.paint(painter, &s, &held(&down), look(1.5), now);
                let size = painted.size;
                assert!(size.x > 0.0 && size.y > 0.0, "{layout:?}");
                let bounds = Rect::from_min_size(Pos2::ZERO, size).expand(0.5);
                for shape in &painted.shapes {
                    let rect = shape.visual_bounding_rect();
                    assert!(bounds.contains_rect(rect), "{layout:?} {rect:?} {size:?}");
                    if let Shape::Text(text) = shape {
                        assert!(!text.galley.elided, "{layout:?} {}", text.galley.text());
                    }
                }
            }
            let mut s = settings(InputLayout::Mouse);
            let size = |s: &InputsSettings| {
                let mut inputs = InputsPainter::default();
                inputs.paint(painter, s, &held(&[]), look(1.0), now).size
            };
            assert_eq!(size(&s), vec2(4.0, 4.0) * UNIT - Vec2::splat(GAP));
            s.mouse_pad = false;
            s.wheel = false;
            assert_eq!(size(&s), vec2(4.0, 4.0) * UNIT - Vec2::splat(GAP));
            assert_eq!(size(&settings(InputLayout::Keys)), Vec2::ZERO);
        });
    }

    #[test]
    fn repaints_only_while_something_fades_and_at_most_60_a_second() {
        assert!(FRAME >= Duration::from_secs(1) / 60);
        with_painter(|painter| {
            let w = vec!["W".to_owned()];
            for layout in [InputLayout::Keys, InputLayout::WasdMouse] {
                let s = settings(layout);
                let mut inputs = InputsPainter::default();
                let start = Instant::now();
                let mut paint = |down: &[String], at| {
                    inputs.paint(painter, &s, &held(down), look(1.0), start + ms(at))
                };
                assert_eq!(paint(&[], 0).repaint, None, "idle");
                assert_eq!(paint(&w, 10).repaint, None, "held");
                assert_eq!(paint(&[], 20).repaint, Some(FRAME), "fading");
                let fading = paint(&[], 60);
                assert_eq!(fading.repaint, Some(FRAME));
                assert!(fading.size.x > 0.0);
                let done = paint(&[], 200);
                assert_eq!(done.repaint, None, "{layout:?}");
                assert_eq!(done.size == Vec2::ZERO, layout == InputLayout::Keys);

                let s = InputsSettings {
                    transitions: false,
                    ..s
                };
                let mut inputs = InputsPainter::default();
                inputs.paint(painter, &s, &held(&w), look(1.0), start);
                let released = inputs.paint(painter, &s, &held(&[]), look(1.0), start + ms(10));
                assert_eq!(released.repaint, None, "no fade");
            }
        });
    }

    #[test]
    fn the_dot_and_the_wheel_come_to_rest() {
        with_painter(|painter| {
            for transitions in [true, false] {
                let s = InputsSettings {
                    transitions,
                    ..settings(InputLayout::Mouse)
                };
                let mut inputs = InputsPainter::default();
                let start = Instant::now();
                let moved = Input {
                    down: &[],
                    movement: (100_000, 0),
                    wheel: 0,
                };
                let first = inputs.paint(painter, &s, &moved, look(1.0), start);
                assert_eq!(first.repaint, Some(FRAME));
                assert_eq!(inputs.dot, vec2(1.0, 0.0), "stays on the pad");
                for n in 1..=60 {
                    inputs.paint(painter, &s, &held(&[]), look(1.0), start + ms(n * 16));
                }
                assert_eq!(inputs.dot, Vec2::ZERO, "{transitions}");
                let turned = Input {
                    down: &[],
                    movement: (0, 0),
                    wheel: -120,
                };
                let at = start + ms(2000);
                let painted = inputs.paint(painter, &s, &turned, look(1.0), at);
                assert_eq!(painted.repaint, Some(FRAME));
                let later = inputs.paint(painter, &s, &held(&[]), look(1.0), at + WHEEL);
                assert_eq!(later.repaint, None);
            }
        });
    }

    #[test]
    fn own_labels_are_used_and_cut() {
        let mut s = InputsSettings::default();
        assert_eq!(label(&s, "LControl", None), "Ctrl");
        s.labels
            .0
            .insert("LControl".into(), "Slide now please".into());
        assert_eq!(label(&s, "LControl", None), "Slide no");
        with_painter(|painter| {
            let mut draw = Draw {
                painter,
                shapes: Vec::new(),
                look: look(1.0),
            };
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(30.0, 30.0));
            draw.text(rect, "WWWWWWWW", Color32::WHITE);
            let Shape::Text(text) = &draw.shapes[0] else {
                panic!("no text");
            };
            assert!(text.galley.elided && text.galley.size().x <= 26.5);
        });
    }
}
