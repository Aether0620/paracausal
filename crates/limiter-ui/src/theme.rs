//! Colours and fonts.

use std::sync::Arc;

use eframe::egui::{
    self, style::ScrollStyle, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Stroke,
};
use limiter_model::Rgb;

pub const BG: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x11);
pub const CARD: Color32 = Color32::from_rgb(0x15, 0x17, 0x1A);
pub const DIVIDER: Color32 = Color32::from_rgb(0x1E, 0x21, 0x24);
pub const FIELD: Color32 = Color32::from_rgb(0x1D, 0x21, 0x24);
pub const FIELD_HOVER: Color32 = Color32::from_rgb(0x25, 0x2A, 0x2E);
pub const TILE: Color32 = Color32::from_rgb(0x1B, 0x1E, 0x21);
pub const TEXT: Color32 = Color32::from_rgb(0xE9, 0xEA, 0xEC);
pub const HINT: Color32 = Color32::from_rgb(0x63, 0x69, 0x6F);
pub const VALUE: Color32 = Color32::from_rgb(0xB8, 0xBC, 0xC1);
pub const SEGMENT: Color32 = Color32::from_rgb(0x8B, 0x90, 0x96);
pub const ICON: Color32 = Color32::from_rgb(0x61, 0x66, 0x6C);
pub const TRACK: Color32 = Color32::from_rgb(0x26, 0x29, 0x2D);
pub const KNOB_OFF: Color32 = Color32::from_rgb(0x78, 0x7E, 0x85);
pub const TRACK_DISABLED: Color32 = Color32::from_rgb(0x1C, 0x1F, 0x22);
pub const KNOB_DISABLED: Color32 = Color32::from_rgb(0x3A, 0x3E, 0x43);
pub const SLIDER_DISABLED: Color32 = Color32::from_rgb(0x4F, 0x54, 0x5A);
pub const SLOT_OFF: Color32 = Color32::from_rgb(0x17, 0x19, 0x1C);
pub const DOT_OFF: Color32 = Color32::from_rgb(0x3F, 0x44, 0x4A);
pub const DROP_BORDER: Color32 = Color32::from_rgb(0x37, 0x3B, 0x40);
pub const PREVIEW_DARK: Color32 = Color32::from_rgb(0x1A, 0x1D, 0x21);
pub const PREVIEW_LIGHT: Color32 = Color32::from_rgb(0xC9, 0xCD, 0xD2);
pub const WARNING: Color32 = Color32::from_rgb(0xE5, 0x6B, 0x5D);

/// Colours derived from the user's accent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Accent {
    pub main: Color32,
    /// Active segments, the eye button and the scrollbar.
    pub dark: Color32,
    /// Version pill.
    pub faint: Color32,
    /// Text on top of `main`.
    pub on_main: Color32,
    /// The window background, where it is not covered by a card.
    pub backdrop: Color32,
}

impl Accent {
    pub fn new(accent: Rgb) -> Self {
        let main = color(accent);
        let luma =
            0.299 * f32::from(accent.0) + 0.587 * f32::from(accent.1) + 0.114 * f32::from(accent.2);
        Self {
            main,
            // Ratios measured between the reference's sampled colours.
            dark: Color32::BLACK.lerp_to_gamma(main, 0.384),
            faint: BG.lerp_to_gamma(main, 0.088),
            on_main: if luma > 90.0 { BG } else { TEXT },
            backdrop: BG,
        }
    }

    /// The same on another window background.
    pub fn on(self, backdrop: Color32) -> Self {
        Self { backdrop, ..self }
    }

    /// `color` if it can be read on the window background, or else dark or
    /// light, whichever stands out more.
    pub fn readable(self, color: Color32) -> Color32 {
        let against = |color| contrast(color, self.backdrop);
        if against(color) >= MIN_CONTRAST {
            color
        } else if against(BG) > against(TEXT) {
            BG
        } else {
            TEXT
        }
    }
}

/// The colours of an overlay widget. A colour that the user has chosen is used
/// as it is, also for texts. Without one, texts are light, or dark on a light
/// background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WidgetColors {
    /// Icons, times and what is on.
    pub highlight: Color32,
    pub text: Color32,
    pub value: Color32,
    /// What is off, and labels: grey, or a dimmer shade of the chosen colour.
    pub off: Color32,
    /// Always a red.
    pub warning: Color32,
    pub background: Color32,
    /// Around texts whose chosen colour is close to the background.
    pub outline: Option<Color32>,
}

impl WidgetColors {
    /// `highlight` is for icons if the user has not chosen a colour.
    pub fn new(chosen: Option<Rgb>, highlight: Rgb, background: Rgb, opacity: f32) -> Self {
        let on = color(background);
        let colors = Self::with_readable_texts(chosen.unwrap_or(highlight), on, opacity);
        let Some(chosen) = chosen.map(color) else {
            return colors;
        };
        let hard_to_read = contrast(chosen, on) < MIN_CONTRAST;
        Self {
            text: chosen,
            value: chosen,
            off: on.lerp_to_gamma(chosen, 0.55),
            outline: hard_to_read.then(|| first_readable(&[BG, TEXT], chosen)),
            ..colors
        }
    }

    fn with_readable_texts(highlight: Rgb, on: Color32, opacity: f32) -> Self {
        let rgb = Color32::from_rgb;
        Self {
            highlight: color(highlight),
            text: first_readable(&[TEXT, BG], on),
            value: first_readable(&[VALUE, BG], on),
            off: first_readable(
                &[
                    HINT,
                    rgb(0xA6, 0xAB, 0xB1),
                    rgb(0xD5, 0xD8, 0xDB),
                    rgb(0x4A, 0x4F, 0x55),
                    rgb(0x2A, 0x2D, 0x31),
                ],
                on,
            ),
            warning: first_readable(
                &[
                    WARNING,
                    rgb(0xFF, 0x9D, 0x90),
                    rgb(0xFF, 0xC9, 0xC2),
                    rgb(0x8B, 0x1A, 0x12),
                    rgb(0x5A, 0x0C, 0x08),
                ],
                on,
            ),
            background: on.gamma_multiply(opacity),
            outline: None,
        }
    }
}

/// The first of these that can be read on the background, or else the best one.
fn first_readable(colors: &[Color32], on: Color32) -> Color32 {
    let against = |color: &Color32| contrast(*color, on);
    let first = colors.iter().find(|c| against(c) >= MIN_CONTRAST);
    let best = colors
        .iter()
        .max_by(|a, b| against(a).total_cmp(&against(b)));
    first.or(best).copied().unwrap_or(TEXT)
}

/// Whether a colour can be told from the background.
pub fn stands_out(foreground: Rgb, background: Rgb) -> bool {
    contrast(color(foreground), color(background)) >= MIN_CONTRAST
}

/// Contrast ratio that a text needs. The default hints have 3.4.
const MIN_CONTRAST: f32 = 3.0;

/// Contrast ratio of two colours as the WCAG defines it, from 1 to 21.
fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |color: Color32| {
        let [r, g, b, _] = egui::Rgba::from(color).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn color(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

pub fn ui_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn mono_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("mono-bold".into()))
}

/// Uses the fonts installed with Windows, falling back to egui's own.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fonts_dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    let families = [
        (
            "segoeui.ttf",
            FontFamily::Proportional,
            FontFamily::Proportional,
        ),
        (
            "seguisb.ttf",
            FontFamily::Name("semibold".into()),
            FontFamily::Proportional,
        ),
        ("consola.ttf", FontFamily::Monospace, FontFamily::Monospace),
        (
            "consolab.ttf",
            FontFamily::Name("mono-bold".into()),
            FontFamily::Monospace,
        ),
    ];
    for (file, family, fallback) in families {
        let mut names = fonts.families.get(&fallback).cloned().unwrap_or_default();
        if let Ok(bytes) = std::fs::read(fonts_dir.join(file)) {
            let mut data = FontData::from_owned(bytes);
            if fallback == FontFamily::Monospace {
                // Consolas sits about 2 points too high at size 12.
                data.tweak.y_offset_factor = 0.16;
            }
            fonts.font_data.insert(file.to_owned(), Arc::new(data));
            names.insert(0, file.to_owned());
        }
        fonts.families.insert(family, names);
    }
    ctx.set_fonts(fonts);
}

/// Styles the few stock egui widgets we use: text fields, menus, colour
/// pickers and tooltips.
pub fn apply_style(ctx: &egui::Context, accent: Accent) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::Vec2::ZERO;
        style.spacing.scroll = ScrollStyle::thin();
        for font in style.text_styles.values_mut() {
            *font = ui_font(12.0);
        }
        let v = &mut style.visuals;
        v.panel_fill = Color32::TRANSPARENT;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, DROP_BORDER);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_corner_radius = CornerRadius::same(8);
        v.override_text_color = Some(VALUE);
        v.extreme_bg_color = FIELD;
        v.selection.bg_fill = accent.dark;
        v.selection.stroke = Stroke::new(1.0, accent.main);
        v.widgets.inactive.bg_fill = FIELD;
        v.widgets.inactive.weak_bg_fill = FIELD;
        v.widgets.hovered.bg_fill = FIELD_HOVER;
        v.widgets.hovered.weak_bg_fill = FIELD_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::NONE;
        v.widgets.active.bg_fill = accent.dark;
        v.widgets.active.weak_bg_fill = accent.dark;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Color32, b: Color32) -> bool {
        a.to_array()
            .iter()
            .zip(b.to_array())
            .all(|(a, b)| a.abs_diff(b) <= 1)
    }

    #[test]
    fn default_accent_reproduces_the_reference_shades() {
        let accent = Accent::new(Rgb(0x0A, 0xAF, 0x97));
        assert!(close(accent.dark, Color32::from_rgb(0x04, 0x43, 0x39)));
        assert!(close(accent.faint, Color32::from_rgb(0x0E, 0x1D, 0x1D)));
        assert_eq!(accent.on_main, BG);
    }

    #[test]
    fn texts_can_be_read_on_every_background() {
        let accent = Accent::new(Rgb(0x0A, 0xAF, 0x97));
        for color in [TEXT, HINT, SEGMENT, ICON] {
            assert_eq!(accent.readable(color), color, "unchanged by default");
            for n in 0..6u32.pow(3) {
                let [r, g, b] = [n / 36, n / 6 % 6, n % 6].map(|c| (c * 51) as u8);
                let on = accent.on(Color32::from_rgb(r, g, b));
                let ratio = contrast(on.readable(color), on.backdrop);
                assert!(ratio >= MIN_CONTRAST, "{ratio} on {:?}", on.backdrop);
            }
        }
    }

    #[test]
    fn the_default_overlay_colours_are_those_of_the_reference() {
        let o = limiter_model::Settings::default();
        let colors = WidgetColors::new(None, o.general.accent, o.overlay.background_color, 1.0);
        let expected = WidgetColors {
            highlight: color(o.general.accent),
            text: TEXT,
            value: VALUE,
            off: HINT,
            warning: WARNING,
            background: BG,
            outline: None,
        };
        assert_eq!(colors, expected);
    }

    #[test]
    fn overlay_texts_can_be_read_on_every_background() {
        let steps = || (0..=255).step_by(17).map(|n| n as u8);
        for (r, g) in steps().flat_map(|r| steps().map(move |g| (r, g))) {
            for b in steps() {
                let on = Rgb(r, g, b);
                let c = WidgetColors::new(None, Rgb(1, 2, 3), on, 0.5);
                for (name, text) in [
                    ("text", c.text),
                    ("value", c.value),
                    ("off", c.off),
                    ("warning", c.warning),
                ] {
                    let ratio = contrast(text, color(on));
                    assert!(ratio >= MIN_CONTRAST, "{name} on {on}: {ratio}");
                }
                assert_eq!(c.highlight, Color32::from_rgb(1, 2, 3), "as chosen");
                // Off is a grey, and a warning is a red.
                let [r, g, b, _] = c.off.to_array();
                assert!(r.abs_diff(g) <= 6 && g.abs_diff(b) <= 6);
                let [r, g, b, _] = c.warning.to_array();
                assert!(r > g.max(b) + 40, "{:?}", c.warning);
            }
        }
        assert!(!stands_out(Rgb(250, 240, 0), Rgb(255, 255, 255)));
        assert!(stands_out(Rgb(250, 240, 0), Rgb(0, 0, 0)));
    }

    #[test]
    fn a_chosen_colour_is_used_for_texts_as_it_is() {
        let (dark, light) = (Rgb(0x0E, 0x0F, 0x11), Rgb(0xF4, 0xF4, 0xF0));
        let accent = Rgb(9, 9, 9);
        for (chosen, on, outlined) in [
            (Rgb(0xFF, 0x60, 0xC0), dark, false),
            (Rgb(0xFF, 0xF0, 0x20), light, true),
            (Rgb(0x20, 0x10, 0x30), dark, true),
            (Rgb(0x20, 0x10, 0x30), light, false),
        ] {
            let c = WidgetColors::new(Some(chosen), accent, on, 1.0);
            assert_eq!([c.highlight, c.text, c.value], [color(chosen); 3]);
            // Dimmer: closer to the background, but not the same.
            assert!(contrast(c.off, color(on)) < contrast(c.text, color(on)));
            assert_ne!(c.off, color(on));
            assert_eq!(c.outline.is_some(), outlined, "{chosen} on {on}");
            if let Some(outline) = c.outline {
                assert!(contrast(outline, c.text) >= MIN_CONTRAST);
            }
            let without = WidgetColors::new(None, accent, on, 1.0);
            assert_eq!(c.warning, without.warning, "still a red");
        }
    }

    #[test]
    fn dark_accents_get_light_text() {
        assert_eq!(Accent::new(Rgb(0x30, 0x20, 0x80)).on_main, TEXT);
    }
}
