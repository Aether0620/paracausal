//! What the widgets show, and how that is drawn.
//!
//! [`Content`] holds the texts as they are on the screen. So two of them that
//! are equal look the same, and the window need not be painted again. The user's
//! look of a widget is not part of it: changed settings paint every window.

use std::time::{Duration, Instant};

use eframe::egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Vec2};
use limiter_model::{
    AppSnapshot, BadgePosition, Direction, Level, ModuleId, Notification, NowPlaying, PlayState,
    Port, Settings, TimerState, WidgetId,
};

use crate::icons::{direction_arrows, Icon};
use crate::images::Images;
use crate::inputs::{shown_keys, Input, InputsPainter, Look, Painted};
use crate::now_playing::{CoverTexture, Widget};
use crate::theme::{mono, mono_bold, semibold, ui_font, WidgetColors};
use crate::widgets::{bytes, clock, clock_tenths, filled, picture};

/// What one window shows. Without `Debug`, since it has the held keys.
#[derive(Clone, PartialEq)]
pub(super) enum Content {
    Logo,
    Crosshair,
    Badges(Vec<Badge>),
    Timer(Timer),
    Net(Vec<Rates>),
    /// The held keys that are shown. The mouse is not part of it.
    Inputs(Vec<String>),
    NowPlaying(NowPlaying),
    Macros(Vec<Line>),
    Notes(Vec<Notification>),
    /// Every widget, to be moved.
    Edit(Vec<(WidgetId, Content)>),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Badge {
    id: ModuleId,
    on: bool,
    time: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Timer {
    label: &'static str,
    /// `None` while it is armed.
    value: Option<String>,
    best: Option<String>,
    /// It asks for its next frame itself, so it needs one when it starts.
    runs: bool,
}

/// Download and upload of a port, each with whether there is any.
type Rates = (Port, (String, bool), (String, bool));

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    name: String,
    detail: String,
    /// In steps of a [`PROGRESS`]th.
    progress: Option<u8>,
}

/// Steps of a progress bar, which is 176 points wide.
const PROGRESS: f32 = 200.0;

impl Line {
    fn new(name: String, detail: String, progress: Option<f32>) -> Self {
        let steps = |progress: f32| (progress.clamp(0.0, 1.0) * PROGRESS).round() as u8;
        Self {
            name,
            detail,
            progress: progress.map(steps),
        }
    }
}

/// What a window remembers between its frames.
#[derive(Default)]
pub(super) struct Live {
    pub inputs: InputsPainter,
    pub cover: CoverTexture,
    /// The frame in which the mouse was read last.
    pub frame: Option<u64>,
}

/// When a clock that shows `elapsed` changes.
fn tick(elapsed: Duration, tenths: bool) -> Duration {
    let step = if tenths { 100 } else { 1000 };
    let left = step - elapsed.as_millis() as u64 % step;
    Duration::from_millis(left + 1)
}

/// What a widget shows at `now`, if anything, and when that changes by itself.
pub(super) fn widget(
    id: WidgetId,
    settings: &Settings,
    snapshot: &AppSnapshot,
    held: &[String],
    now: Instant,
) -> (Option<Content>, Option<Duration>) {
    let timer = |label, timer: TimerState, best: Option<Duration>, tenths: bool| {
        let elapsed = timer.elapsed(now);
        let text = if tenths { clock_tenths } else { clock };
        let runs = timer.running_since.is_some();
        let content = Content::Timer(Timer {
            label,
            value: (!timer.armed).then(|| text(elapsed)),
            best: best.map(|best| format!("PB {}", clock_tenths(best))),
            runs,
        });
        (Some(content), runs.then(|| tick(elapsed, tenths)))
    };
    match id {
        WidgetId::Badges => badges(settings, snapshot, now),
        WidgetId::ActivityTimer => timer("ACTIVITY", snapshot.activity_timer, None, false),
        WidgetId::RunTimer => timer("RUN", snapshot.run_timer, snapshot.run_best, true),
        WidgetId::FirstInputTimer => timer("FIRST INPUT", snapshot.first_input_timer, None, true),
        WidgetId::NetMonitor => {
            let text = |rate: f32| (format!("{}/s", bytes(f64::from(rate))), rate > 0.0);
            let ports = [Port::P3074, Port::P27k, Port::P30k].map(|port| {
                let rate = snapshot.rate(port);
                (port, text(rate.download), text(rate.upload))
            });
            (Some(Content::Net(ports.to_vec())), None)
        }
        // Also without a key, since a released one still fades.
        WidgetId::KeyDisplay => {
            let keys = shown_keys(settings.overlay.inputs.layout, held.to_vec());
            (Some(Content::Inputs(keys)), None)
        }
        WidgetId::NowPlaying => {
            let hide = settings.overlay.now_playing_hide_paused;
            let shown = matches!(&snapshot.now_playing, NowPlaying::Track(track)
                if !(hide && track.state == PlayState::Paused));
            let content = shown.then(|| Content::NowPlaying(snapshot.now_playing.clone()));
            (content, None)
        }
        WidgetId::MacroStatus => (some(macros(settings, snapshot), Content::Macros), None),
        WidgetId::Notifications => {
            let list = &snapshot.notifications;
            let newest = &list[list.len().saturating_sub(4)..];
            (some(newest.to_vec(), Content::Notes), None)
        }
    }
}

fn some<T>(list: Vec<T>, content: fn(Vec<T>) -> Content) -> Option<Content> {
    (!list.is_empty()).then(|| content(list))
}

fn badges(
    settings: &Settings,
    snapshot: &AppSnapshot,
    now: Instant,
) -> (Option<Content>, Option<Duration>) {
    let o = &settings.overlay;
    let show_inactive = o.show_inactive && o.badge_position == BadgePosition::Default;
    let mut next: Option<Duration> = None;
    let mut shown = Vec::new();
    for id in ModuleId::ALL.iter().copied() {
        let state = snapshot.module(id);
        let on = state.is_active();
        // With everything shown, only list the plain port blocks and whatever
        // else is on, or the row would fill the screen.
        if !on && !(show_inactive && is_main_module(id)) {
            continue;
        }
        let time = state.active_since.filter(|_| o.active_time).map(|since| {
            let elapsed = now.saturating_duration_since(since);
            let change = tick(elapsed, false);
            next = Some(next.map_or(change, |next| next.min(change)));
            if elapsed.as_secs() < 60 {
                format!("{}s", elapsed.as_secs())
            } else {
                clock(elapsed)
            }
        });
        shown.push(Badge { id, on, time });
    }
    (some(shown, Content::Badges), next)
}

/// Modules listed by "Show inactive modules".
fn is_main_module(id: ModuleId) -> bool {
    matches!(
        id,
        ModuleId::Dl3074
            | ModuleId::Ul3074
            | ModuleId::Dl27k
            | ModuleId::Ul27k
            | ModuleId::Block30k
            | ModuleId::Block7500
    )
}

fn macros(settings: &Settings, snapshot: &AppSnapshot) -> Vec<Line> {
    let swap = snapshot
        .swap
        .filter(|s| settings.swaps.get(s.profile).swap_counter)
        .map(|s| {
            let detail = s
                .total
                .map_or_else(|| s.done.to_string(), |t| format!("{} / {t}", s.done));
            let progress = s.total.map(|t| s.done as f32 / t.max(1) as f32);
            Line::new(format!("Swap {}", s.profile.label()), detail, progress)
        });
    let macros = snapshot
        .macros
        .iter()
        .map(|m| Line::new(m.name.clone(), m.detail.clone(), m.progress));
    swap.into_iter().chain(macros).take(6).collect()
}

// ---- Drawing ----

/// Longest line of a notification.
const NOTE_WIDTH: f32 = 400.0;

/// Collects the shapes of one widget with its top left at the origin.
pub(super) struct Drawing<'a> {
    pub painter: &'a Painter,
    pub shapes: Vec<Shape>,
    pub size: Vec2,
    pub scale: f32,
    pub colors: WidgetColors,
    pub live: &'a mut Live,
    /// Mouse movement and wheel to show, taken by the first drawing.
    pub mouse: &'a mut (i32, i32, i32),
    pub now: Instant,
    /// When a painter wants to draw again.
    pub repaint: Option<Duration>,
}

impl Drawing<'_> {
    pub fn widget(&mut self, settings: &Settings, content: &Content, images: &mut Images) {
        match content {
            Content::Badges(badges) => self.badges(settings, badges, images),
            Content::Timer(timer) => self.timer(timer),
            Content::Net(rates) => self.net_monitor(rates),
            Content::Inputs(down) => self.inputs(settings, down),
            Content::NowPlaying(now_playing) => self.now_playing(settings, now_playing),
            Content::Macros(lines) => self.macros(lines),
            Content::Notes(notes) => self.notifications(notes),
            // These are not widgets.
            Content::Logo | Content::Crosshair | Content::Edit(_) => {}
        }
    }

    fn look(&self) -> Look {
        Look {
            colors: self.colors,
            scale: self.scale,
        }
    }

    fn take(&mut self, painted: Painted) {
        self.shapes = painted.shapes;
        self.size = painted.size;
        self.repaint = painted.repaint;
    }

    fn inputs(&mut self, settings: &Settings, down: &[String]) {
        let (dx, dy, wheel) = std::mem::take(self.mouse);
        let input = Input {
            down,
            movement: (dx, dy),
            wheel,
        };
        let look = self.look();
        let inputs = &settings.overlay.inputs;
        let painter = self.painter;
        let painted = self
            .live
            .inputs
            .paint(painter, inputs, &input, look, self.now);
        self.take(painted);
    }

    fn now_playing(&mut self, settings: &Settings, now_playing: &NowPlaying) {
        let o = &settings.overlay;
        let widget = Widget {
            now_playing,
            cover: o.now_playing_cover,
            progress: o.now_playing_progress,
        };
        let look = self.look();
        let painted = widget.paint(self.painter, &mut self.live.cover, look, self.now);
        self.take(painted);
    }

    /// Unscaled text; returns its unscaled width.
    fn text(&mut self, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32) -> f32 {
        let font = FontId::new(font.size * self.scale, font.family);
        let galley = self.painter.layout_no_wrap(text.to_owned(), font, color);
        let rect = anchor.anchor_size(pos * self.scale, galley.size());
        let width = rect.width() / self.scale;
        self.shapes.push(Shape::galley(rect.min, galley, color));
        width
    }

    fn width(&self, text: &str, font: FontId) -> f32 {
        let galley = self
            .painter
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE);
        galley.size().x
    }

    fn rect(&mut self, rect: Rect, radius: f32, fill: Color32) {
        self.shapes.push(filled(rect, radius, fill, self.scale));
    }

    fn icon(&mut self, icon: Icon, center: Pos2, scale: f32, color: Color32) {
        let shapes = icon.shapes(self.painter, center * self.scale, scale * self.scale, color);
        self.shapes.extend(shapes);
    }

    /// Grows the widget to include this unscaled rect.
    fn grow(&mut self, rect: Rect) {
        self.size = self.size.max(rect.max.to_vec2() * self.scale);
    }

    fn panel(&mut self, rect: Rect) {
        self.rect(rect, 8.0, self.colors.background);
        self.grow(rect);
    }

    fn badges(&mut self, settings: &Settings, badges: &[Badge], images: &mut Images) {
        let o = &settings.overlay;
        let height = 26.0;

        let mut x = 0.0;
        for Badge { id, on, time } in badges {
            let (info, on) = (id.info(), *on);
            let color = if on {
                self.colors.highlight
            } else {
                self.colors.off
            };
            let pill = self.shapes.len();
            self.shapes.push(Shape::Noop);
            let left = x;
            x += 11.0;
            let y = height / 2.0;
            if o.badge_icons {
                let custom = settings
                    .general
                    .badge_icons
                    .0
                    .get(id)
                    .and_then(|path| images.get(self.painter.ctx(), path).ok());
                if let Some(texture) = custom {
                    let rect = Rect::from_center_size(pos2(x + 8.0, y), Vec2::splat(18.0));
                    let tint = Color32::WHITE.gamma_multiply(if on { 1.0 } else { 0.4 });
                    self.shapes.push(picture(&texture, rect * self.scale, tint));
                } else {
                    self.icon(Icon::for_group(info.group), pos2(x + 8.0, y), 0.95, color);
                }
                x += 16.0;
            } else {
                x += self.text(
                    pos2(x, y),
                    Align2::LEFT_CENTER,
                    info.badge,
                    semibold(13.0),
                    if on {
                        self.colors.text
                    } else {
                        self.colors.off
                    },
                );
            }
            if o.direction_arrows && info.direction != Direction::None {
                x += 4.0;
                for arrow in direction_arrows(info.direction) {
                    self.icon(*arrow, pos2(x + 4.0, y), 0.9, color);
                    x += 9.0;
                }
            }
            if let Some(time) = time {
                x += 6.0;
                x += self.text(
                    pos2(x, y),
                    Align2::LEFT_CENTER,
                    time,
                    mono(12.0),
                    self.colors.highlight,
                );
            }
            x += 11.0;
            let rect = Rect::from_min_max(pos2(left, 0.0), pos2(x, height));
            self.shapes[pill] = Shape::rect_filled(
                rect * self.scale,
                height / 2.0 * self.scale,
                self.colors.background,
            );
            x += 6.0;
            self.grow(rect);
        }
    }

    fn timer(&mut self, timer: &Timer) {
        let Timer {
            label, value, best, ..
        } = timer;
        let (value, color) = match value {
            Some(value) => (value.as_str(), self.colors.text),
            None => ("armed", self.colors.highlight),
        };
        let label_width = self.width(label, ui_font(10.0));
        // Digits have equal widths, so the panel does not wobble.
        let mut width = 12.0 + label_width + 10.0 + self.width(value, mono_bold(16.0)) + 12.0;
        if let Some(best) = best {
            width += 10.0 + self.width(best, mono(11.0));
        }
        self.panel(Rect::from_min_size(Pos2::ZERO, vec2(width, 28.0)));
        let y = 14.0;
        self.text(
            pos2(12.0, y),
            Align2::LEFT_CENTER,
            label,
            ui_font(10.0),
            self.colors.off,
        );
        let x = 12.0 + label_width + 10.0;
        let value_width = self.text(
            pos2(x, y),
            Align2::LEFT_CENTER,
            value,
            mono_bold(16.0),
            color,
        );
        if let Some(best) = best {
            self.text(
                pos2(x + value_width + 10.0, y),
                Align2::LEFT_CENTER,
                best,
                mono(11.0),
                self.colors.off,
            );
        }
    }

    fn net_monitor(&mut self, rates: &[Rates]) {
        let size = vec2(214.0, 12.0 + 18.0 * rates.len() as f32);
        self.panel(Rect::from_min_size(Pos2::ZERO, size));
        for (i, (port, download, upload)) in rates.iter().enumerate() {
            let y = 15.0 + 18.0 * i as f32;
            self.text(
                pos2(12.0, y),
                Align2::LEFT_CENTER,
                port.label(),
                semibold(12.0),
                self.colors.value,
            );
            for (icon, (value, some), right) in [
                (Icon::ArrowDown, download, 128.0),
                (Icon::ArrowUp, upload, 204.0),
            ] {
                let (icon_color, color) = if *some {
                    (self.colors.highlight, self.colors.text)
                } else {
                    (self.colors.off, self.colors.off)
                };
                self.icon(icon, pos2(right - 67.0, y), 0.8, icon_color);
                let at = pos2(right, y);
                self.text(at, Align2::RIGHT_CENTER, value, mono(11.0), color);
            }
        }
    }

    fn macros(&mut self, lines: &[Line]) {
        for (i, line) in lines.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(0.0, 34.0 * i as f32), vec2(200.0, 30.0));
            self.panel(rect);
            let y = rect.top() + 13.0;
            self.text(
                pos2(12.0, y),
                Align2::LEFT_CENTER,
                &line.name,
                semibold(12.0),
                self.colors.text,
            );
            self.text(
                pos2(188.0, y),
                Align2::RIGHT_CENTER,
                &line.detail,
                mono(12.0),
                self.colors.highlight,
            );
            if let Some(progress) = line.progress {
                let track = Rect::from_min_size(
                    pos2(12.0, rect.bottom() - 6.0),
                    vec2(176.0 * f32::from(progress) / PROGRESS, 2.0),
                );
                self.rect(track, 1.0, self.colors.highlight);
            }
        }
    }

    fn notifications(&mut self, newest: &[Notification]) {
        // Long ones, such as the result of a swap, get more lines.
        let font = FontId::new(12.0 * self.scale, ui_font(12.0).family);
        let texts: Vec<_> = newest
            .iter()
            .map(|n| {
                let (text, color) = (n.text.clone(), self.colors.text);
                let width = NOTE_WIDTH * self.scale;
                self.painter.layout(text, font.clone(), color, width)
            })
            .collect();
        let widths = texts.iter().map(|text| text.size().x / self.scale + 36.0);
        let width = widths.fold(0.0, f32::max);
        let mut top = 0.0;
        for (notification, text) in newest.iter().zip(texts) {
            let height = (text.size().y / self.scale + 14.0).max(30.0);
            let rect = Rect::from_min_size(pos2(0.0, top), vec2(width, height));
            top += height + 4.0;
            self.panel(rect);
            let color = match notification.level {
                Level::Info => self.colors.value,
                Level::Success => self.colors.highlight,
                Level::Warning => self.colors.warning,
            };
            if notification.level == Level::Warning {
                // Not only a colour, which can look like the user's own.
                let at = pos2(14.0, rect.center().y);
                self.text(at, Align2::CENTER_CENTER, "!", semibold(15.0), color);
            } else {
                self.shapes.push(Shape::circle_filled(
                    pos2(14.0, rect.center().y) * self.scale,
                    3.0 * self.scale,
                    color,
                ));
            }
            let at = pos2(24.0, rect.center().y) * self.scale;
            let at = Align2::LEFT_CENTER.anchor_size(at, text.size()).min;
            self.shapes.push(Shape::galley(at, text, self.colors.text));
        }
    }
}
