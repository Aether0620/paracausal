//! Custom-painted controls and the card layout.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Galley, Key,
    Painter, Popup, PopupCloseBehavior, Pos2, Rect, Response, Sense, Shape, Stroke, TextEdit,
    TextureHandle, Ui, UiBuilder, Vec2,
};
use limiter_model::Rgb;

use crate::icons::Icon;
use crate::theme::*;

pub const ROW_HEIGHT: f32 = 40.0;
const PADDING: f32 = 14.0;
const CONTROL_GAP: f32 = 6.0;
const FIELD_RADIUS: CornerRadius = CornerRadius::same(7);
pub const CARD_RADIUS: CornerRadius = CornerRadius::same(12);

// ---- Text ----

pub fn text(
    painter: &Painter,
    pos: Pos2,
    anchor: Align2,
    text: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    painter.text(pos, anchor, text, font, color)
}

/// The layout of one line of text, cut off with `…` at `width`.
pub fn elided(
    painter: &Painter,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    painter.layout_job(job)
}

/// A filled rounded rect of an overlay widget, given unscaled.
pub fn filled(rect: Rect, radius: f32, fill: Color32, scale: f32) -> Shape {
    Shape::rect_filled(rect * scale, radius * scale, fill)
}

/// A picture, as large as fits in this square without changing its proportions.
pub fn picture(texture: &TextureHandle, rect: Rect, tint: Color32) -> Shape {
    let size = texture.resolution_vec2();
    let size = size * (rect.width() / size.max_elem().max(1.0));
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let fitted = Rect::from_center_size(rect.center(), size);
    Shape::image(texture.id(), fitted, uv, tint)
}

/// One line of text, cut off with `…` at `width`.
pub fn text_elided(
    painter: &Painter,
    left_center: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    let galley = elided(painter, width, text, font, color);
    let rect = Align2::LEFT_CENTER.anchor_size(left_center, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// Text on as many lines as it needs.
pub fn text_wrapped(
    painter: &Painter,
    left_top: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) {
    let galley = painter.layout(text.to_owned(), font, color, width);
    painter.galley(left_top, galley, color);
}

/// A spaced uppercase header, centred vertically on `left_center`.
pub fn header(painter: &Painter, left_center: Pos2, title: &str, color: Color32) {
    let format = egui::TextFormat {
        font_id: ui_font(10.0),
        color,
        extra_letter_spacing: 1.6,
        ..Default::default()
    };
    let job = egui::text::LayoutJob::single_section(title.to_uppercase(), format);
    let galley = painter.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(left_center, galley.size());
    painter.galley(rect.min, galley, color);
}

/// `75` seconds as `1:15`, with hours when needed.
pub fn clock(time: Duration) -> String {
    let s = time.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn clock_tenths(time: Duration) -> String {
    format!("{}.{}", clock(time), time.subsec_millis() / 100)
}

/// A size with a decimal unit, such as `1.2 MB`.
pub fn bytes(n: f64) -> String {
    if n < 1000.0 {
        format!("{n:.0} B")
    } else if n < 1e6 {
        format!("{:.1} KB", n / 1e3)
    } else if n < 1e9 {
        format!("{:.1} MB", n / 1e6)
    } else {
        format!("{:.1} GB", n / 1e9)
    }
}

/// Last part of a path, for hints.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

// ---- Values ----

/// How a number field shows and reads its value.
#[derive(Clone, Copy)]
pub enum Unit {
    None,
    Secs,
    Millis,
    /// Bytes per second, edited in KB/s.
    Rate,
}

impl Unit {
    fn suffix(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Secs => "s",
            Self::Millis => "ms",
            Self::Rate => "KB/s",
        }
    }

    fn format(self, value: f64) -> String {
        let shown = if matches!(self, Self::Rate) {
            value / 1000.0
        } else {
            value
        };
        // At most two decimals, without trailing zeros.
        let rounded = (shown * 100.0).round() / 100.0;
        format!("{rounded}{}", self.suffix())
    }

    /// Accepts the field's own format, with or without the unit. `ms` and
    /// `s` are converted. Words such as `off` and `any` mean 0.
    fn parse(self, text: &str) -> Option<f64> {
        let text = text.trim().to_lowercase();
        if matches!(text.as_str(), "" | "off" | "any" | "none") {
            return Some(0.0);
        }
        let split = text
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | ',')))
            .unwrap_or(text.len());
        let number: f64 = text[..split].replace(',', ".").parse().ok()?;
        Some(match (self, text[split..].trim()) {
            (Self::Secs, "ms") => number / 1000.0,
            (Self::Millis, "s") => number * 1000.0,
            (Self::Rate, _) => number * 1000.0,
            _ => number,
        })
    }
}

pub trait Number: Copy {
    fn to_f64(self) -> f64;
    fn from_f64(value: f64) -> Self;
}

impl Number for f32 {
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
    fn from_f64(value: f64) -> Self {
        value as Self
    }
}

impl Number for u32 {
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
    fn from_f64(value: f64) -> Self {
        value.round() as Self
    }
}

// ---- Basic controls ----

/// A filled button-like box. Returns the click response.
pub fn button_at(ui: &Ui, id: egui::Id, rect: Rect, label: &str, enabled: bool) -> Response {
    let response = click_area(ui, id, rect, enabled);
    let (fill, color) = match (enabled, response.hovered()) {
        (false, _) => (SLOT_OFF, HINT.gamma_multiply(0.7)),
        (true, false) => (FIELD, VALUE),
        (true, true) => (FIELD_HOVER, TEXT),
    };
    ui.painter().rect_filled(rect, FIELD_RADIUS, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        ui_font(11.5),
        color,
    );
    response
}

/// Like [`button_at`], filled with the accent.
pub fn accent_button_at(
    ui: &Ui,
    id: egui::Id,
    rect: Rect,
    label: &str,
    accent: Accent,
) -> Response {
    let response = click_area(ui, id, rect, true);
    ui.painter().rect_filled(rect, FIELD_RADIUS, accent.main);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        ui_font(12.0),
        accent.on_main,
    );
    response
}

pub fn click_area(ui: &Ui, id: egui::Id, rect: Rect, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

fn toggle_at(ui: &Ui, id: egui::Id, rect: Rect, on: &mut bool, enabled: bool, accent: Accent) {
    let response = click_area(ui, id, rect, enabled);
    if response.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_with_time(id, *on, 0.1);
    let (track, knob) = if enabled {
        (
            TRACK.lerp_to_gamma(accent.main, t),
            KNOB_OFF.lerp_to_gamma(BG, t),
        )
    } else {
        (TRACK_DISABLED, KNOB_DISABLED)
    };
    ui.painter().rect_filled(rect, rect.height() / 2.0, track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 8.0, knob);
}

/// Equal segments on a track, one of them active.
pub fn segmented_at<T: PartialEq + Copy>(
    ui: &Ui,
    id: egui::Id,
    rect: Rect,
    value: &mut T,
    options: &[(&str, T)],
    enabled: bool,
    accent: Accent,
) {
    ui.painter().rect_filled(rect, CornerRadius::same(8), FIELD);
    let inner = rect.shrink(3.0);
    let width = inner.width() / options.len() as f32;
    for (i, (label, option)) in options.iter().enumerate() {
        let segment = Rect::from_min_size(
            inner.min + vec2(width * i as f32, 0.0),
            vec2(width, inner.height()),
        );
        let response = click_area(ui, id.with(i), segment, enabled);
        if response.clicked() {
            *value = *option;
        }
        let color = if *value == *option {
            ui.painter()
                .rect_filled(segment, CornerRadius::same(6), accent.dark);
            accent.main
        } else if response.hovered() && enabled {
            TEXT
        } else {
            SEGMENT
        };
        ui.painter().text(
            segment.center(),
            Align2::CENTER_CENTER,
            label,
            ui_font(11.5),
            color,
        );
    }
}

/// A single-line text field that keeps its own draft while focused.
/// Returns the new text when editing ends, unless it was cancelled.
fn text_field_at(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    shown: &str,
    initial: &str,
    enabled: bool,
    masked: bool,
) -> Option<String> {
    ui.painter().rect_filled(rect, FIELD_RADIUS, FIELD);
    let draft: Option<String> = ui.data(|d| d.get_temp(id));
    let Some(mut draft) = draft else {
        let response = click_area(ui, id.with("open"), rect, enabled);
        if response.hovered() && enabled {
            ui.painter().rect_filled(rect, FIELD_RADIUS, FIELD_HOVER);
        }
        let color = if enabled { VALUE } else { HINT };
        let painter = ui.painter().with_clip_rect(rect.shrink2(vec2(6.0, 0.0)));
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            shown,
            mono(12.0),
            color,
        );
        if response.clicked() {
            ui.data_mut(|d| d.insert_temp(id, initial.to_owned()));
            ui.memory_mut(|m| m.request_focus(id));
        }
        return None;
    };
    let response = ui.put(
        rect.shrink2(vec2(8.0, 0.0)),
        TextEdit::singleline(&mut draft)
            .id(id)
            .password(masked)
            .font(mono(12.0))
            .text_color(TEXT)
            .frame(Frame::NONE)
            .align(Align2::CENTER_CENTER)
            .cursor_at_end(true)
            .char_limit(200),
    );
    if masked && !response.has_focus() {
        // The undo history has the text as well.
        ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
    }
    if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
        let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
        return (!cancelled).then_some(draft);
    }
    if !response.has_focus() && !response.gained_focus() {
        // Another page was shown in between: drop the stale draft.
        ui.data_mut(|d| d.remove::<String>(id));
        return None;
    }
    ui.data_mut(|d| d.insert_temp(id, draft));
    None
}

/// Editable name used by keybind profile tabs.
pub fn name_field_at(ui: &mut Ui, id: egui::Id, rect: Rect, name: &str) -> Option<String> {
    text_field_at(ui, id, rect, name, name, true, false)
}

pub fn start_name_edit(ui: &Ui, id: egui::Id, name: &str) {
    ui.data_mut(|d| d.insert_temp(id, name.to_owned()));
    ui.memory_mut(|m| m.request_focus(id));
}

pub fn is_editing(ui: &Ui, id: egui::Id) -> bool {
    ui.data(|d| d.get_temp::<String>(id)).is_some()
}

/// Opens a colour picker below `button` when it is clicked.
pub fn color_popup(button: &Response, color: &mut Rgb) {
    Popup::from_toggle_button_response(button)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            ui.spacing_mut().slider_width = 200.0;
            let mut current = crate::theme::color(*color);
            let changed = egui::color_picker::color_picker_color32(
                ui,
                &mut current,
                egui::color_picker::Alpha::Opaque,
            );
            if changed {
                *color = Rgb(current.r(), current.g(), current.b());
            }
        });
}

/// Opens a list below `button` when it is clicked.
pub fn choice_popup<T: PartialEq + Copy>(
    button: &Response,
    value: &mut T,
    options: impl Iterator<Item = (&'static str, T)>,
) {
    let width = button.rect.width().max(150.0);
    Popup::menu(button).show(|ui| {
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .show(ui, |ui| {
                ui.set_width(width);
                for (label, option) in options {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
                    if response.hovered() {
                        ui.painter().rect_filled(rect, FIELD_RADIUS, FIELD_HOVER);
                    }
                    let color = if *value == option { TEXT } else { SEGMENT };
                    ui.painter().text(
                        rect.left_center() + vec2(10.0, 0.0),
                        Align2::LEFT_CENTER,
                        label,
                        ui_font(12.0),
                        color,
                    );
                    if response.clicked() {
                        *value = option;
                        ui.close();
                    }
                }
            });
    });
}

// ---- Cards and rows ----

/// A settings row: label and hint on the left, controls added from the right.
pub struct Row<'u> {
    pub ui: &'u mut Ui,
    pub rect: Rect,
    pub enabled: bool,
    /// Size of value fields, buttons and segmented controls, if not default.
    pub control: Option<Vec2>,
    accent: Accent,
    id: egui::Id,
    /// Right edge for the next control.
    right: f32,
    controls: usize,
    /// End of the label and hint.
    text_end: f32,
}

impl<'u> Row<'u> {
    pub fn new(
        ui: &'u mut Ui,
        id: egui::Id,
        rect: Rect,
        label: &str,
        hint: &str,
        enabled: bool,
        accent: Accent,
    ) -> Self {
        let y = rect.center().y;
        let color = if enabled { TEXT } else { HINT };
        let left = pos2(rect.left() + PADDING, y);
        let mut end = text(
            ui.painter(),
            left,
            Align2::LEFT_CENTER,
            label,
            ui_font(13.0),
            color,
        )
        .right();
        if !hint.is_empty() {
            let pos = pos2(end + 12.0, y + 0.5);
            end = text(
                ui.painter(),
                pos,
                Align2::LEFT_CENTER,
                hint,
                ui_font(11.0),
                HINT,
            )
            .right();
        }
        Self {
            right: rect.right() - PADDING,
            text_end: end,
            ui,
            rect,
            enabled,
            control: None,
            accent,
            id,
            controls: 0,
        }
    }

    /// Reserves space for a control and gives it an id.
    pub fn place(&mut self, size: Vec2) -> (Rect, egui::Id) {
        let center = pos2(self.right - size.x / 2.0, self.rect.center().y);
        self.right -= size.x + CONTROL_GAP;
        self.controls += 1;
        (
            Rect::from_center_size(center, size),
            self.id.with(self.controls),
        )
    }

    pub fn toggle(&mut self, on: &mut bool) {
        let (rect, id) = self.place(vec2(40.0, 22.0));
        toggle_at(self.ui, id, rect, on, self.enabled, self.accent);
    }

    /// Number field. `zero` replaces the text for 0, such as `off`.
    pub fn value(&mut self, value: &mut impl Number, unit: Unit, zero: Option<&str>) {
        let (rect, id) = self.place(self.control.unwrap_or(vec2(112.0, 28.0)));
        let current = value.to_f64();
        let shown = match zero {
            Some(zero) if current == 0.0 => zero.to_owned(),
            _ => unit.format(current),
        };
        if let Some(text) = text_field_at(self.ui, id, rect, &shown, &shown, self.enabled, false) {
            if let Some(new) = unit.parse(&text).filter(|_| text != shown) {
                *value = Number::from_f64(new);
            }
        }
    }

    /// Free text field. Returns the new text when editing ends.
    pub fn text_field(&mut self, width: f32, shown: &str, initial: &str) -> Option<String> {
        let height = self.control.map_or(28.0, |c| c.y);
        let (rect, id) = self.place(vec2(width, height));
        text_field_at(self.ui, id, rect, shown, initial, self.enabled, false)
    }

    /// Field for something secret: it starts empty and shows only dots.
    /// Returns the new text when editing ends.
    pub fn secret_field(&mut self, width: f32, shown: &str) -> Option<String> {
        let (rect, id) = self.place(vec2(width, 28.0));
        text_field_at(self.ui, id, rect, shown, "", self.enabled, true)
    }

    pub fn button(&mut self, label: &str) -> Response {
        self.button_if(label, true)
    }

    pub fn button_if(&mut self, label: &str, enabled: bool) -> Response {
        let (rect, id) = self.place(self.control.unwrap_or(vec2(84.0, 30.0)));
        button_at(self.ui, id, rect, label, enabled && self.enabled)
    }

    /// Button with a list below it.
    pub fn picker<T: PartialEq + Copy>(
        &mut self,
        label: &str,
        value: &mut T,
        options: impl Iterator<Item = (&'static str, T)>,
    ) {
        self.picker_of(136.0, label, value, options);
    }

    /// A picker with room for long names.
    pub fn wide_picker<T: PartialEq + Copy>(
        &mut self,
        label: &str,
        value: &mut T,
        options: impl Iterator<Item = (&'static str, T)>,
    ) {
        self.picker_of(230.0, label, value, options);
    }

    fn picker_of<T: PartialEq + Copy>(
        &mut self,
        width: f32,
        label: &str,
        value: &mut T,
        options: impl Iterator<Item = (&'static str, T)>,
    ) {
        let (rect, id) = self.place(vec2(width, 30.0));
        let response = button_at(self.ui, id, rect, label, self.enabled);
        Icon::ChevronDown.paint(
            self.ui.painter(),
            rect.right_center() - vec2(12.0, 0.0),
            0.9,
            SEGMENT,
        );
        choice_popup(&response, value, options);
    }

    pub fn segmented<T: PartialEq + Copy>(&mut self, value: &mut T, options: &[(&str, T)]) {
        let width = self.control.map_or(168.0, |c| c.x);
        let (rect, id) = self.place(vec2(width, 28.0));
        segmented_at(self.ui, id, rect, value, options, self.enabled, self.accent);
    }

    /// Slider between `left` and `right` points from the row's edges.
    pub fn slider(
        &mut self,
        value: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        edges: (f32, f32),
        shown: &str,
    ) {
        let track = Rect::from_x_y_ranges(
            self.rect.left() + edges.0..=self.rect.right() - edges.1,
            self.rect.center().y - 1.5..=self.rect.center().y + 1.5,
        );
        let id = self.id.with("slider");
        let sense = if self.enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let response = self
            .ui
            .interact(track.expand2(vec2(8.0, 10.0)), id, sense)
            .on_hover_cursor(CursorIcon::PointingHand);
        if let Some(pos) = response.interact_pointer_pos().filter(|_| self.enabled) {
            let t = egui::remap_clamp(pos.x, track.x_range(), 0.0..=1.0);
            *value = egui::lerp(range.clone(), t);
        }
        let t = egui::remap_clamp(*value, range, 0.0..=1.0);
        let x = egui::lerp(track.x_range(), t);
        let painter = self.ui.painter();
        let (fill, knob, color) = if self.enabled {
            (self.accent.main, TEXT, SEGMENT)
        } else {
            (KNOB_DISABLED, SLIDER_DISABLED, SLIDER_DISABLED)
        };
        painter.rect_filled(track, 1.5, TRACK);
        painter.rect_filled(track.with_max_x(x), 1.5, fill);
        painter.circle_filled(pos2(x, track.center().y), 6.0, knob);
        painter.text(
            pos2(self.right, self.rect.center().y),
            Align2::RIGHT_CENTER,
            shown,
            mono(12.0),
            color,
        );
    }

    /// Plain text at the right edge.
    pub fn status(&mut self, label: &str, dot: Color32) {
        let color = if self.enabled { VALUE } else { HINT };
        let y = self.rect.center().y;
        let rect = self.ui.painter().text(
            pos2(self.right, y),
            Align2::RIGHT_CENTER,
            label,
            mono(12.0),
            color,
        );
        self.ui
            .painter()
            .circle_filled(pos2(rect.left() - 11.0, y), 3.0, dot);
        self.right = rect.left() - 14.0 - CONTROL_GAP;
    }

    /// Hint text that may be long, cut off before the controls. Call last.
    pub fn long_hint(&mut self, hint: &str, color: Color32) {
        let pos = pos2(self.text_end + 12.0, self.rect.center().y + 0.5);
        text_elided(
            self.ui.painter(),
            pos,
            self.right - pos.x - 8.0,
            hint,
            ui_font(11.0),
            color,
        );
    }
}

/// A rounded card that grows with its rows.
pub struct Card<'u> {
    pub ui: &'u mut Ui,
    accent: Accent,
    id: egui::Id,
    first: bool,
}

impl Card<'_> {
    fn next(&mut self, height: f32) -> Rect {
        let width = self.ui.available_width();
        let (_, rect) = self.ui.allocate_space(vec2(width, height));
        if !std::mem::take(&mut self.first) {
            divider(self.ui.painter(), rect, rect.top());
        }
        rect
    }

    pub fn row(&mut self, label: &str, hint: &str) -> Row<'_> {
        self.row_if(true, label, hint)
    }

    pub fn row_if(&mut self, enabled: bool, label: &str, hint: &str) -> Row<'_> {
        let rect = self.next(ROW_HEIGHT);
        let id = self.id.with(label);
        Row::new(self.ui, id, rect, label, hint, enabled, self.accent)
    }

    /// A row of another height, without a hint.
    pub fn row_of(&mut self, height: f32, label: &str) -> Row<'_> {
        let rect = self.next(height);
        let id = self.id.with(label);
        Row::new(self.ui, id, rect, label, "", true, self.accent)
    }

    /// Wrapping hint-coloured text.
    pub fn note(&mut self, note: &str) {
        self.wrapped(note, HINT);
    }

    /// A note about something the user has to do.
    pub fn warning(&mut self, note: &str) {
        self.wrapped(note, WARNING);
    }

    fn wrapped(&mut self, note: &str, color: Color32) {
        let width = self.ui.available_width() - 2.0 * PADDING;
        let galley = self
            .ui
            .painter()
            .layout(note.to_owned(), ui_font(11.0), color, width);
        let rect = self.next(galley.size().y + 19.0);
        self.ui
            .painter()
            .galley(rect.min + vec2(PADDING, 6.0), galley, color);
    }

    /// A label with a wrapping description next to it.
    pub fn help_row(&mut self, label: &str, help: &str) {
        const COLUMN: f32 = 150.0;
        let width = self.ui.available_width() - COLUMN - 2.0 * PADDING;
        let painter = self.ui.painter();
        let galley = painter.layout(help.to_owned(), ui_font(11.5), SEGMENT, width);
        let rect = self.next((galley.size().y + 20.0).max(ROW_HEIGHT));
        let painter = self.ui.painter();
        let y = rect.center().y;
        text(
            painter,
            pos2(rect.left() + PADDING, y),
            Align2::LEFT_CENTER,
            label,
            ui_font(13.0),
            TEXT,
        );
        let left = rect.left() + PADDING + COLUMN;
        painter.galley(pos2(left, y - galley.size().y / 2.0), galley, SEGMENT);
    }

    /// Empty space for custom content.
    pub fn space(&mut self, height: f32) -> Rect {
        self.next(height)
    }
}

pub fn divider(painter: &Painter, rect: Rect, y: f32) {
    painter.hline(
        rect.left() + PADDING..=rect.right() - PADDING,
        y,
        Stroke::new(1.0, DIVIDER),
    );
}

/// A header with a card below it, in the standard page layout.
pub fn section(ui: &mut Ui, accent: Accent, title: &str, add_rows: impl FnOnce(&mut Card<'_>)) {
    let (_, head) = ui.allocate_space(vec2(ui.available_width(), 22.0));
    header(
        ui.painter(),
        pos2(head.left() + 2.0, head.top() + 11.5),
        title,
        accent.readable(HINT),
    );
    card(ui, accent, title, add_rows);
    ui.add_space(12.0);
}

/// A card without a header.
pub fn card(ui: &mut Ui, accent: Accent, id: &str, add_rows: impl FnOnce(&mut Card<'_>)) {
    let background = ui.painter().add(Shape::Noop);
    let top = ui.cursor().min;
    let width = ui.available_width();
    let id = ui.scope_id().with(id);
    let mut card = Card {
        ui,
        accent,
        id,
        first: true,
    };
    add_rows(&mut card);
    let rect = Rect::from_min_max(top, pos2(top.x + width, ui.cursor().top()));
    ui.painter()
        .set(background, Shape::rect_filled(rect, CARD_RADIUS, CARD));
}

/// A card at a fixed position with its header inside, for pages with their
/// own layout.
pub fn fixed_card(ui: &Ui, rect: Rect, title: &str) {
    ui.painter().rect_filled(rect, CARD_RADIUS, CARD);
    header(ui.painter(), rect.min + vec2(PADDING, 19.0), title, HINT);
}

/// A row at a fixed position, optionally with a divider above it.
pub fn fixed_row<'u>(
    ui: &'u mut Ui,
    accent: Accent,
    rect: Rect,
    with_divider: bool,
    label: &str,
    hint: &str,
    enabled: bool,
) -> Row<'u> {
    if with_divider {
        divider(ui.painter(), rect, rect.top());
    }
    let id = ui
        .scope_id()
        .with((label, rect.left() as i32, rect.top() as i32));
    Row::new(ui, id, rect, label, hint, enabled, accent)
}

// ---- Scrolling ----

/// A vertical scroll area with the reference's thin scrollbar at `bar_x`.
pub fn scroll(
    ui: &mut Ui,
    accent: Accent,
    salt: &str,
    rect: Rect,
    bar_x: f32,
    add_contents: impl FnOnce(&mut Ui),
) {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(salt));
    let output = scroll_area(ui, salt).show(&mut child, add_contents);
    let (offset, height) = (output.state.clamped_offset().y, output.content_size.y);
    scrollbar(ui, accent, salt, offset, height, rect, bar_x);
}

/// Scroll area without a bar, to be paired with [`scrollbar`].
pub fn scroll_area(ui: &Ui, salt: &str) -> egui::ScrollArea {
    let mut area = egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    let dragged_to = ui.scope_id().with((salt, "thumb target"));
    if let Some(offset) = ui.data_mut(|d| d.remove_temp::<f32>(dragged_to)) {
        area = area.vertical_scroll_offset(offset);
    }
    area
}

/// The thin scrollbar for a view of `content` points at `offset`.
pub fn scrollbar(
    ui: &Ui,
    accent: Accent,
    salt: &str,
    offset: f32,
    content: f32,
    rect: Rect,
    bar_x: f32,
) {
    let view = rect.height();
    if content <= view + 1.0 {
        return;
    }
    let length = (view * view / content).max(24.0);
    let travel = view - length;
    let max_offset = content - view;
    let top = rect.top() + travel * (offset / max_offset).clamp(0.0, 1.0);
    let thumb = Rect::from_min_size(pos2(bar_x, top), vec2(3.0, length));
    let response = ui.interact(
        thumb.expand2(vec2(5.0, 0.0)),
        ui.scope_id().with((salt, "thumb")),
        Sense::drag(),
    );
    if response.dragged() {
        let y = offset + response.drag_delta().y * max_offset / travel.max(1.0);
        let id = ui.scope_id().with((salt, "thumb target"));
        ui.data_mut(|d| d.insert_temp(id, y.clamp(0.0, max_offset)));
        ui.ctx().request_repaint();
    }
    let color = if response.hovered() || response.dragged() {
        accent.main
    } else {
        accent.dark
    };
    ui.painter().rect_filled(thumb, 1.5, color);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_format_like_the_reference() {
        assert_eq!(Unit::Secs.format(15.0), "15s");
        assert_eq!(Unit::Secs.format(f64::from(0.1_f32)), "0.1s");
        assert_eq!(Unit::Millis.format(150.0), "150ms");
        assert_eq!(Unit::None.format(718.0), "718");
        assert_eq!(Unit::Rate.format(125_000.0), "125KB/s");
    }

    #[test]
    fn values_parse_with_or_without_units() {
        assert_eq!(Unit::Secs.parse("2.5"), Some(2.5));
        assert_eq!(Unit::Secs.parse(" 1500 ms"), Some(1.5));
        assert_eq!(Unit::Millis.parse("2s"), Some(2000.0));
        assert_eq!(Unit::Millis.parse("60ms"), Some(60.0));
        assert_eq!(Unit::Rate.parse("80KB/s"), Some(80_000.0));
        assert_eq!(Unit::None.parse("any"), Some(0.0));
        assert_eq!(Unit::None.parse("abc"), None);
    }

    #[test]
    fn formats_times_and_sizes() {
        assert_eq!(clock(Duration::from_secs(75)), "1:15");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
        assert_eq!(clock_tenths(Duration::from_millis(9_870)), "0:09.8");
        assert_eq!(bytes(1_234.0), "1.2 KB");
        assert_eq!(file_name("C:\\a\\b.png"), "b.png");
    }
}
