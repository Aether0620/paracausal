//! Crosshair options with a live preview.

use eframe::egui::{pos2, vec2, Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui};
use limiter_model::{BindAction, CrosshairStyle, FileTarget, KeyTarget, Rgb, UiCommand};

use super::{bind_field, Cx};
use crate::overlay::lock;
use crate::theme::*;
use crate::widgets::{
    button_at, click_area, color_popup, file_name, fixed_card, fixed_row, header, text,
    text_elided, Row, CARD_RADIUS,
};

const SWATCHES: [Rgb; 6] = [
    Rgb(0x00, 0xFF, 0x7F),
    Rgb(0xFF, 0x3B, 0x3B),
    Rgb(0x00, 0xE5, 0xFF),
    Rgb(0xFF, 0xE6, 0x00),
    Rgb(0xFF, 0x4D, 0xFF),
    Rgb(0xFF, 0xFF, 0xFF),
];
/// Slider edges: the track runs from x=190 to x=391.
const EDGES: (f32, f32) = (110.0, 64.0);
/// Tops of the Look and Size cards.
const LOOK: f32 = 284.0;
const SIZE: f32 = 418.0;

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    drop_image(ui, cx);

    card(ui, cx, 114.0, 108.0, "Crosshair");
    row(
        ui,
        cx,
        114.0,
        0,
        "Show crosshair",
        "only over Destiny",
        true,
    )
    .toggle(&mut cx.settings.crosshair.enabled);
    row(
        ui,
        cx,
        114.0,
        1,
        "Hide in menus",
        "while Destiny shows a mouse pointer",
        true,
    )
    .toggle(&mut cx.settings.crosshair.hide_in_menus);
    let mut bind = row(ui, cx, 114.0, 2, "Toggle bind", "click to set", true);
    bind.control = Some(vec2(120.0, 24.0));
    bind_field(
        &mut bind,
        cx,
        KeyTarget::Bind(BindAction::ToggleCrosshair),
        "Not set",
    );

    look(ui, cx);
    size(ui, cx);
    preview(ui, cx);
    custom_image(ui, cx);
}

fn card(ui: &Ui, cx: &Cx<'_>, y: f32, height: f32, title: &str) {
    let left = cx.origin + vec2(82.0, y - 10.5);
    header(ui.painter(), left, title, cx.accent.readable(HINT));
    ui.painter()
        .rect_filled(cx.at(80.0, y, 375.0, height), CARD_RADIUS, CARD);
}

fn row<'u>(
    ui: &'u mut Ui,
    cx: &Cx<'_>,
    top: f32,
    index: usize,
    label: &str,
    hint: &str,
    enabled: bool,
) -> Row<'u> {
    let rect = cx.at(80.0, top + 36.0 * index as f32, 375.0, 36.0);
    fixed_row(ui, cx.accent, rect, index > 0, label, hint, enabled)
}

fn look(ui: &mut Ui, cx: &mut Cx<'_>) {
    card(ui, cx, LOOK, 108.0, "Look");
    let mut style = row(ui, cx, LOOK, 0, "Style", "", true);
    style.control = Some(vec2(180.0, 28.0));
    style.segmented(
        &mut cx.settings.crosshair.style,
        &[
            ("Dot", CrosshairStyle::Dot),
            ("Plus", CrosshairStyle::Plus),
            ("Custom", CrosshairStyle::Custom),
        ],
    );

    let drawn = cx.settings.crosshair.style != CrosshairStyle::Custom;
    let hex = cx.settings.crosshair.color.to_string();
    let mut colors = row(ui, cx, LOOK, 1, "Color", &hex, drawn);
    let current = &mut cx.settings.crosshair.color;
    colors.control = Some(vec2(64.0, 24.0));
    let custom = colors.button("Custom");
    color_popup(&custom, current);
    for swatch in SWATCHES.into_iter().rev() {
        let (rect, id) = colors.place(vec2(18.0, 18.0));
        let response = click_area(colors.ui, id, rect, drawn);
        let painter = colors.ui.painter();
        let strength = if drawn { 1.0 } else { 0.3 };
        painter.circle_filled(rect.center(), 9.0, color(swatch).gamma_multiply(strength));
        if *current == swatch && drawn {
            painter.circle_stroke(rect.center(), 10.5, Stroke::new(1.5, TEXT));
        }
        if response.clicked() {
            *current = swatch;
        }
    }

    row(
        ui,
        cx,
        LOOK,
        2,
        "Outline",
        "dark edge for bright scenes",
        drawn,
    )
    .toggle(&mut cx.settings.crosshair.outline);
}

fn size(ui: &mut Ui, cx: &mut Cx<'_>) {
    card(ui, cx, SIZE, 144.0, "Size");
    let style = cx.settings.crosshair.style;
    let plus = style == CrosshairStyle::Plus;
    let mut pixels = |index, label, value: &mut u32, range: (f32, f32), enabled| {
        let mut position = *value as f32;
        let shown = format!("{value}px");
        row(ui, cx, SIZE, index, label, "", enabled).slider(
            &mut position,
            range.0..=range.1,
            EDGES,
            &shown,
        );
        *value = position.round() as u32;
    };
    let mut s = cx.settings.crosshair.clone();
    if style == CrosshairStyle::Custom {
        pixels(0, "Size", &mut s.image_size, (8.0, 512.0), true);
    } else {
        pixels(0, "Size", &mut s.size, (1.0, 50.0), true);
    }
    pixels(1, "Thickness", &mut s.thickness, (1.0, 10.0), plus);
    pixels(2, "Gap", &mut s.gap, (0.0, 20.0), plus);
    let shown = format!("{:.0}%", s.opacity * 100.0);
    row(ui, cx, SIZE, 3, "Opacity", "", true).slider(&mut s.opacity, 0.05..=1.0, EDGES, &shown);
    cx.settings.crosshair = s;
}

fn preview(ui: &Ui, cx: &Cx<'_>) {
    let card = cx.at(469.0, 114.0, 251.0, 448.0);
    fixed_card(ui, card, "Preview");
    text(
        ui.painter(),
        card.right_top() + vec2(-14.0, 19.5),
        Align2::RIGHT_CENTER,
        "actual size",
        ui_font(11.0),
        HINT,
    );
    let area = Rect::from_min_max(card.min + vec2(14.0, 34.0), card.max - vec2(14.0, 14.0));
    let (left, right) = area.split_left_right_at_fraction(0.5);
    let r = 8;
    let painter = ui.painter();
    painter.rect_filled(
        left,
        CornerRadius {
            nw: r,
            sw: r,
            ne: 0,
            se: 0,
        },
        PREVIEW_DARK,
    );
    painter.rect_filled(
        right,
        CornerRadius {
            nw: 0,
            sw: 0,
            ne: r,
            se: r,
        },
        PREVIEW_LIGHT,
    );
    crate::crosshair::paint(
        ui.ctx(),
        &painter.with_clip_rect(area),
        area.center(),
        &cx.settings.crosshair,
        &mut lock(&cx.shared.images),
    );
}

fn custom_image(ui: &Ui, cx: &mut Cx<'_>) {
    let card = cx.at(80.0, 578.0, 640.0, 150.0);
    fixed_card(ui, card, "Custom image");
    let path = cx.settings.crosshair.image.clone();
    let browse = cx.at(630.0, 586.0, 76.0, 24.0);
    if button_at(ui, ui.scope_id().with("browse"), browse, "Browse", true).clicked() {
        cx.send(UiCommand::PickFile(FileTarget::CrosshairImage));
    }
    let remove = cx.at(546.0, 586.0, 76.0, 24.0);
    if button_at(
        ui,
        ui.scope_id().with("remove"),
        remove,
        "Remove",
        path.is_some(),
    )
    .clicked()
    {
        let s = &mut cx.settings.crosshair;
        s.image = None;
        if s.style == CrosshairStyle::Custom {
            s.style = CrosshairStyle::Dot;
        }
        return;
    }

    let zone = cx.at(94.0, 616.0, 612.0, 98.0);
    let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
    let border = if hovering {
        cx.accent.main
    } else {
        DROP_BORDER
    };
    let painter = ui.painter();
    painter.rect_stroke(zone, 8.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let center = zone.center();
    let Some(path) = path else {
        text(
            painter,
            center - vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            "Drag and drop an image here",
            semibold(12.5),
            SEGMENT,
        );
        text(
            painter,
            center + vec2(0.0, 11.0),
            Align2::CENTER_CENTER,
            "PNG with transparency works best · JPG, WEBP, BMP, GIF also work",
            ui_font(11.0),
            HINT,
        );
        return;
    };
    let mut left = zone.left_center() + vec2(18.0, 0.0);
    let loaded = lock(&cx.shared.images).get(ui.ctx(), &path);
    let (detail, detail_color) = match &loaded {
        Ok(texture) => {
            let size = texture.resolution_vec2();
            let shown = size * (64.0 / size.max_elem().max(1.0));
            let rect = Rect::from_center_size(left + vec2(32.0, 0.0), shown);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(texture.id(), rect, uv, eframe::egui::Color32::WHITE);
            left.x += 80.0;
            (format!("{} x {} pixels", size.x, size.y), HINT)
        }
        Err(error) => (error.clone(), WARNING),
    };
    let width = zone.right() - left.x - 16.0;
    text_elided(
        painter,
        left - vec2(0.0, 10.0),
        width,
        file_name(&path),
        semibold(12.5),
        VALUE,
    );
    let shown = text_elided(
        painter,
        left + vec2(0.0, 11.0),
        width,
        &detail,
        ui_font(11.0),
        detail_color,
    );
    ui.interact(shown, ui.scope_id().with("image detail"), Sense::hover())
        .on_hover_text(detail);
}

/// Uses an image dropped anywhere on the page.
fn drop_image(ui: &Ui, cx: &mut Cx<'_>) {
    let dropped = ui.input(|i| {
        i.raw
            .dropped_files
            .first()
            .map(|file| file.path().to_string_lossy().into_owned())
    });
    if let Some(path) = dropped.filter(|p| !p.is_empty()) {
        lock(&cx.shared.images).forget(&path);
        cx.settings.crosshair.image = Some(path);
        cx.settings.crosshair.style = CrosshairStyle::Custom;
    }
}
