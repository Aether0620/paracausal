//! The pages of the main window.

mod crosshair;
mod general;
mod help;
mod home;
mod instance;
mod keybinds;
pub(crate) mod log;
mod modules;
mod overlay;
pub(crate) mod run;
mod scripts;
pub(crate) mod swaps;

use eframe::egui::{vec2, Pos2, Rect, Ui};
use limiter_model::{
    AppSnapshot, Chord, FileTarget, KeyTarget, ModuleId, ModuleKind, PixelTarget, Rgb, Settings,
    SwapProfileId, UiCommand, WidgetId,
};

use crate::icons::Icon;
use crate::now_playing::CoverTexture;
use crate::overlay::Shared;
use crate::theme::{mono, Accent, FIELD, FIELD_HOVER, HINT, VALUE};
use crate::widgets::{click_area, color_popup, scroll, Card, Row};

/// Shown wherever 75 Damage is set up, because a mistake here makes it fail.
const DAMAGE_75_WARNING: &str =
    "75 Damage: have Duality and Lorentz Driver in the energy slot or the energy slot's \
     inventory. Keep your hands off the mouse while it runs.";

/// A page of the main window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Page {
    #[default]
    Home,
    Modules,
    Swaps,
    Keybinds,
    Overlay,
    Crosshair,
    General,
    Log,
    Scripts,
    /// Opened from the title bar.
    Help,
}

impl Page {
    pub const ALL: [Self; 10] = [
        Self::Home,
        Self::Modules,
        Self::Swaps,
        Self::Keybinds,
        Self::Overlay,
        Self::Crosshair,
        Self::General,
        Self::Log,
        Self::Scripts,
        Self::Help,
    ];

    pub(crate) const SIDEBAR: [(Self, Icon); 9] = [
        (Self::Home, Icon::Home),
        (Self::Modules, Icon::Switch),
        (Self::Swaps, Icon::Swap),
        (Self::Keybinds, Icon::Keyboard),
        (Self::Overlay, Icon::Sliders),
        (Self::Crosshair, Icon::Crosshair),
        (Self::Scripts, Icon::Play),
        (Self::General, Icon::Gear),
        (Self::Log, Icon::Chart),
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Modules => "Modules",
            Self::Swaps => "Swaps",
            Self::Keybinds => "Keybinds",
            Self::Overlay => "Overlay",
            Self::Crosshair => "Crosshair",
            Self::General => "General",
            Self::Log => "Log",
            Self::Scripts => "Scripts",
            Self::Help => "Help",
        }
    }

    pub(crate) fn shows_live_data(self) -> bool {
        matches!(self, Self::Home | Self::Swaps | Self::Log | Self::Scripts)
    }
}

/// A capture the user started and the app has not finished.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Capture {
    Key(KeyTarget),
    Pixel(PixelTarget),
}

/// What the main window remembers between frames.
pub struct UiState {
    pub page: Page,
    pub capture: Option<Capture>,
    pub swaps: swaps::State,
    pub keybinds: keybinds::State,
    pub log: log::State,
    /// Widget chosen under Overlay > Widget look.
    pub look_widget: WidgetId,
    /// Module chosen under General > Badge icon.
    pub icon_module: ModuleId,
    /// The app was told that the user looks at 75 Damage.
    pub gun_icons_wanted: bool,
    /// The key chosen under Overlay > Inputs > own labels.
    pub label_key: &'static str,
    /// The cover on Home.
    pub(crate) cover: CoverTexture,
    pub(crate) search: crate::search::State,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            page: Page::default(),
            capture: None,
            swaps: swaps::State::default(),
            keybinds: keybinds::State::default(),
            log: log::State::default(),
            look_widget: WidgetId::NetMonitor,
            icon_module: ModuleId::Dl3074,
            gun_icons_wanted: false,
            label_key: "W",
            cover: CoverTexture::default(),
            search: Default::default(),
        }
    }
}

/// Everything a page can read and change.
pub struct Cx<'a> {
    pub settings: &'a mut Settings,
    pub snapshot: &'a AppSnapshot,
    pub state: &'a mut UiState,
    pub accent: Accent,
    pub commands: &'a mut Vec<UiCommand>,
    pub shared: &'a Shared,
    /// Where the pages are placed from: the top left of the window while the
    /// sidebar is collapsed.
    pub origin: Pos2,
}

impl Cx<'_> {
    pub fn send(&mut self, command: UiCommand) {
        self.commands.push(command);
    }

    /// Rect in page coordinates.
    pub fn at(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.origin + vec2(x, y), vec2(w, h))
    }

    /// Starts a capture, or cancels it if it is already running.
    pub fn toggle_capture(&mut self, capture: Capture) {
        if self.state.capture.is_some() {
            self.send(UiCommand::CancelCapture);
        }
        if self.state.capture == Some(capture) {
            self.state.capture = None;
            return;
        }
        self.state.capture = Some(capture);
        self.send(match capture {
            Capture::Key(target) => UiCommand::StartKeyCapture(target),
            Capture::Pixel(target) => UiCommand::StartPixelCapture(target),
        });
    }

    /// Turns a toggle module on or off, or runs a one-shot module.
    pub fn activate(&mut self, module: ModuleId) {
        let command = match module.info().kind {
            ModuleKind::OneShot => UiCommand::TriggerModule(module),
            ModuleKind::Toggle => UiCommand::SetModule {
                module,
                on: !self.snapshot.module(module).is_active(),
            },
        };
        self.send(command);
    }
}

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    match cx.state.page {
        Page::Home => standard(ui, cx, "home", home::show),
        Page::Modules => standard(ui, cx, "modules", modules::show),
        Page::Swaps => swaps::show(ui, cx),
        Page::Keybinds => keybinds::show(ui, cx),
        Page::Overlay => standard(ui, cx, "overlay", overlay::show),
        Page::Crosshair => crosshair::show(ui, cx),
        Page::General => standard(ui, cx, "general", general::show),
        Page::Log => log::show(ui, cx),
        Page::Scripts => standard(ui, cx, "scripts", scripts::show),
        Page::Help => standard(ui, cx, "help", help::show),
    }
}

/// The standard scrolling column of sections.
fn standard(ui: &mut Ui, cx: &mut Cx<'_>, id: &str, page: fn(&mut Ui, &mut Cx<'_>)) {
    let rect = cx.at(80.0, 64.0, 634.0, 707.0);
    let accent = cx.accent;
    scroll(ui, accent, id, rect, cx.origin.x + 720.0, |ui| page(ui, cx));
}

/// A field that shows a key chord and captures a new one when clicked.
/// Right-click clears it.
fn bind_field(row: &mut Row<'_>, cx: &mut Cx<'_>, target: KeyTarget, empty: &str) {
    let size = row.control.unwrap_or(vec2(132.0, 24.0));
    let enabled = row.enabled;
    let (rect, id) = row.place(size);
    let response = click_area(row.ui, id, rect, enabled);
    let capture = Capture::Key(target);
    let capturing = cx.state.capture == Some(capture);
    let label = if capturing {
        "Press a key...".to_owned()
    } else {
        cx.settings
            .chord(target)
            .map_or_else(|| empty.to_owned(), Chord::display)
    };
    let (fill, color) = if capturing {
        (cx.accent.dark, cx.accent.main)
    } else if response.hovered() && enabled {
        (FIELD_HOVER, VALUE)
    } else {
        (FIELD, if enabled { VALUE } else { HINT })
    };
    let painter = row.ui.painter();
    painter.rect_filled(rect, 7.0, fill);
    painter
        .with_clip_rect(rect.shrink(4.0).intersect(painter.clip_rect()))
        .text(
            rect.center(),
            eframe::egui::Align2::CENTER_CENTER,
            label,
            mono(12.0),
            color,
        );
    if response.clicked() {
        cx.toggle_capture(capture);
    }
    if enabled && response.secondary_clicked() {
        cx.settings.set_chord(target, Chord::default());
    }
    if enabled && !capturing {
        response.on_hover_text(match target {
            KeyTarget::Game(_) => "Click to set one key, right-click to reset",
            _ => "Click to set, right-click to clear",
        });
    }
}

/// Choose and Reset buttons for a file setting.
fn file_buttons(
    row: &mut Row<'_>,
    commands: &mut Vec<UiCommand>,
    is_set: bool,
    target: FileTarget,
) -> bool {
    let reset = row.button_if("Reset", is_set).clicked();
    if row.button("Choose").clicked() {
        commands.push(UiCommand::PickFile(target));
    }
    reset
}

/// A colour with a hex field, a picker and a way back to the default.
fn color_row(card: &mut Card<'_>, label: &str, hint: &str, color: &mut Rgb, default: Rgb) {
    let mut row = card.row(label, hint);
    if row.button_if("Reset", *color != default).clicked() {
        *color = default;
    }
    pick_color(&mut row, color);
}

/// The same for a colour that is `other` until the user chooses one.
fn own_color_row(card: &mut Card<'_>, label: &str, hint: &str, own: &mut Option<Rgb>, other: Rgb) {
    let mut row = card.row(label, hint);
    if row.button_if("Reset", own.is_some()).clicked() {
        *own = None;
    }
    let mut color = own.unwrap_or(other);
    pick_color(&mut row, &mut color);
    if color != own.unwrap_or(other) {
        *own = Some(color);
    }
}

fn pick_color(row: &mut Row<'_>, color: &mut Rgb) {
    let pick = row.button("Pick");
    color_popup(&pick, color);
    let hex = color.to_string();
    if let Some(text) = row.text_field(84.0, &hex, &hex) {
        if let Some(new) = Rgb::parse(&text) {
            *color = new;
        }
    }
}

/// `Skip profile` or `Profile 2`.
pub(crate) fn swap_profile_name(id: SwapProfileId) -> String {
    match id {
        SwapProfileId::Numbered(_) => format!("Profile {}", id.label()),
        SwapProfileId::Skip => "Skip profile".to_owned(),
    }
}
