//! The search in the sidebar: an index of what the pages hold, the list of
//! results, and the flash on the row that was chosen.
//!
//! Pages tell where their rows are with [`mark`] and [`mark_section`], which the
//! usual rows and cards do by themselves. The index names them the same way, and
//! a test fails if a page draws a row that the index does not have.

use std::sync::{Arc, Mutex};

use eframe::egui::{
    self, pos2, style::ScrollAnimation, vec2, Align, Align2, Context, Event, Frame, Id, Key,
    Modifiers, Order, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui,
};
use limiter_model::{
    AppSnapshot, BindAction, GameKey, Gun, ModuleGroup, Port, SwapEnd, SwapOrder, SwapProfileId,
    UiCommand,
};

use crate::icons::Icon;
use crate::overlay::lock;
use crate::pages::{log, swaps, Page, UiState};
use crate::theme::*;
use crate::widgets::{click_area, text, text_elided};

/// How long the flash takes, in seconds. It has two pulses.
const FLASH: f64 = 1.5;
const POPUP_WIDTH: f32 = 400.0;
const RESULT: f32 = 40.0;
/// Results on the screen at once.
const VISIBLE: usize = 8;

// ---- The flash ----

/// A card title and a row label. A card itself has an empty title.
type Target = (String, String);

#[derive(Default)]
struct Flash {
    page: Page,
    /// What to flash: the first of these that the page draws.
    targets: Vec<Target>,
    /// The title of the card that is being drawn.
    card: String,
    /// Where each target is in this frame, and what it is clipped to.
    found: Vec<Option<(Rect, Rect)>>,
    /// Which one it is, once the page was drawn.
    chosen: Option<usize>,
    /// When the flash began, after it was scrolled into view.
    began: Option<f64>,
}

type Shared = Arc<Mutex<Flash>>;

fn flash_id() -> Id {
    Id::unique("search flash")
}

fn flash(ctx: &Context) -> Option<Shared> {
    ctx.data(|d| d.get_temp(flash_id()))
}

/// Every row that was drawn, for the test that the index has them all.
#[cfg(test)]
pub(crate) fn drawn(ctx: &Context) -> Vec<Target> {
    ctx.data(|d| d.get_temp(Id::unique("search drawn")))
        .unwrap_or_default()
}

#[cfg(test)]
fn record(ctx: &Context, card: &str, label: &str) {
    ctx.data_mut(|d| {
        let all: &mut Vec<Target> = d.get_temp_mut_or_default(Id::unique("search drawn"));
        all.push((card.to_owned(), label.to_owned()));
    });
}

/// Which card the rows that follow are in.
pub fn heading(ctx: &Context, title: &str) {
    #[cfg(test)]
    ctx.data_mut(|d| d.insert_temp(Id::unique("search card"), title.to_owned()));
    if let Some(flash) = flash(ctx) {
        title.clone_into(&mut lock(&flash).card);
    }
}

/// A row, or something like one, of the card with the last [`heading`].
pub fn mark(ui: &Ui, label: &str, rect: Rect) {
    #[cfg(test)]
    {
        let card: String = ui
            .data(|d| d.get_temp(Id::unique("search card")))
            .unwrap_or_default();
        record(ui.ctx(), &card, label);
    }
    if let Some(flash) = flash(ui.ctx()) {
        let card = lock(&flash).card.clone();
        found(ui, &flash, &card, label, rect);
    }
}

/// A whole card with its title.
pub fn mark_section(ui: &Ui, title: &str, rect: Rect) {
    #[cfg(test)]
    record(ui.ctx(), "", title);
    if let Some(flash) = flash(ui.ctx()) {
        found(ui, &flash, "", title, rect);
    }
}

fn found(ui: &Ui, flash: &Shared, card: &str, label: &str, rect: Rect) {
    let mut flash = lock(flash);
    let is_it = |(c, l): &Target| c == card && l == label;
    let Some(index) = flash.targets.iter().position(is_it) else {
        return;
    };
    if flash.found[index].is_some() {
        return;
    }
    flash.found[index] = Some((rect, ui.clip_rect()));
    let scroll = flash.chosen == Some(index) && flash.began.is_none();
    drop(flash);
    if scroll {
        let tall = rect.height() > ui.clip_rect().height() * 0.8;
        let align = if tall { Align::TOP } else { Align::Center };
        ui.scroll_to_rect_animation(rect, Some(align), ScrollAnimation::none());
    }
}

/// Call before the page is drawn.
pub fn begin_page(ctx: &Context) {
    heading(ctx, "");
    if let Some(flash) = flash(ctx) {
        lock(&flash).found.iter_mut().for_each(|f| *f = None);
    }
}

/// Call after the page is drawn. Paints the flash and asks for the next frame of
/// it. Nothing is left once it is over.
pub fn end_page(ui: &Ui, page: Page, accent: Accent) {
    let ctx = ui.ctx();
    let Some(shared) = flash(ctx) else {
        return;
    };
    let mut flash = lock(&shared);
    let now = ctx.input(|i| i.time);
    // The first frame finds out which target there is. The next one scrolls to
    // it, and the flash begins after that.
    let found_now = flash.chosen.is_none();
    if found_now {
        flash.chosen = flash.found.iter().position(Option::is_some);
    }
    let place = flash.chosen.and_then(|i| flash.found[i]);
    let over = flash.began.is_some_and(|began| now - began >= FLASH);
    let Some((rect, clip)) = place.filter(|_| !over && flash.page == page) else {
        drop(flash);
        ctx.data_mut(|d| d.remove::<Shared>(flash_id()));
        // Without the outline.
        ctx.request_repaint();
        return;
    };
    match flash.began {
        None if found_now => {}
        None => flash.began = Some(now),
        Some(began) => {
            let strength = strength(now - began);
            let painter = ui.painter().with_clip_rect(clip);
            // Only an outline, so no text is covered.
            for (grow, width, alpha) in [(2.0, 4.0, 0.25), (0.0, 1.5, 0.9)] {
                painter.rect_stroke(
                    rect.shrink(2.0).expand(grow),
                    10.0,
                    Stroke::new(width, accent.main.gamma_multiply(alpha * strength)),
                    StrokeKind::Middle,
                );
            }
        }
    }
    ctx.request_repaint();
}

/// Two pulses that fade in and out.
fn strength(time: f64) -> f32 {
    let t = (time / FLASH).clamp(0.0, 1.0) as f32;
    (t * std::f32::consts::TAU).sin().abs()
}

/// Where the flash is now, while it is painted.
#[cfg(test)]
pub(crate) fn flashing(ctx: &Context) -> Option<(Target, Rect, Rect)> {
    let shared = flash(ctx)?;
    let flash = lock(&shared);
    flash.began?;
    let index = flash.chosen?;
    let (rect, clip) = flash.found[index]?;
    Some((flash.targets[index].clone(), rect, clip))
}

// ---- The index ----

/// The tab that an entry is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    None,
    Swaps(swaps::Tab),
    Log(log::Tab),
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Swaps(swaps::Tab::Sequence) => "Sequence",
            Self::Swaps(swaps::Tab::Ports) => "Ports",
            Self::Swaps(swaps::Tab::Timing) => "Timing",
            Self::Swaps(swaps::Tab::Advanced) => "Advanced",
            Self::Log(log::Tab::Log) => "Log",
            Self::Log(log::Tab::Stats) => "Stats",
            Self::Log(log::Tab::Crashes) => "Crashes",
        }
    }
}

/// What a swap profile has to be for a row to be there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Needs {
    Nothing,
    Numbered,
    End(SwapEnd),
    CustomOrder,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub page: Page,
    pub tab: Tab,
    pub name: String,
    /// The card it is in, if that is not the entry itself.
    section: String,
    /// Hint and other words that it is found by.
    words: &'static str,
    /// What to flash, best first.
    pub targets: Vec<Target>,
    pub needs: Needs,
}

impl Entry {
    /// Such as `Modules > 7500`.
    pub fn path(&self) -> String {
        let mut path = self.page.title().to_owned();
        for part in [self.tab.title(), &self.section] {
            if !part.is_empty() && !path.ends_with(part) {
                path.push_str(" > ");
                path.push_str(part);
            }
        }
        path
    }
}

fn target(card: &str, label: &str) -> Target {
    (card.to_owned(), label.to_owned())
}

#[derive(Default)]
struct Index {
    entries: Vec<Entry>,
    page: Page,
    tab: Option<Tab>,
}

impl Index {
    fn on(&mut self, page: Page, tab: Tab) {
        self.page = page;
        self.tab = Some(tab);
    }

    fn add(&mut self, name: &str, section: &str, words: &'static str, targets: Vec<Target>) {
        self.entries.push(Entry {
            page: self.page,
            tab: self.tab.unwrap_or(Tab::None),
            name: name.to_owned(),
            section: section.to_owned(),
            words,
            targets,
            needs: Needs::Nothing,
        });
    }

    /// A card. `or` is where to go while it is not shown.
    fn card(&mut self, title: &str, words: &'static str, or: &[(&str, &str)]) {
        let mut targets = vec![target("", title)];
        targets.extend(or.iter().map(|(c, l)| target(c, l)));
        self.add(title, "", words, targets);
    }

    /// Rows of a card, as label and words. Without `or`, a row that is not shown
    /// leads to its card.
    fn rows(&mut self, card: &str, rows: &[(&str, &'static str)], or: &[(&str, &str)]) {
        for (label, words) in rows {
            let mut targets = vec![target(card, label)];
            targets.extend(or.iter().map(|(c, l)| target(c, l)));
            if !card.is_empty() {
                targets.push(target("", card));
            }
            self.add(label, card, words, targets);
        }
    }

    fn needs(&mut self, name: &str, needs: Needs) {
        let page = self.page;
        for entry in &mut self.entries {
            if entry.page == page && entry.name == name {
                entry.needs = needs;
            }
        }
    }

    /// The page itself, which leads to its first card.
    fn page(&mut self, page: Page, words: &'static str, card: &str, label: &str) {
        self.on(page, Tab::None);
        self.add(page.title(), "", words, vec![target(card, label)]);
    }
}

/// Everything that can be found.
pub fn index(snapshot: &AppSnapshot) -> Vec<Entry> {
    let mut i = Index::default();
    i.page(Page::Home, "start", "", "Live traffic");
    i.page(Page::Modules, "options settings", "", "3074");
    i.page(Page::Swaps, "loadout", "", "Swap profiles");
    i.page(Page::Keybinds, "hotkey keys", "", "Keybind profiles");
    i.page(Page::Overlay, "widgets hud", "", "Widgets");
    i.page(Page::Crosshair, "reticle", "", "Crosshair");
    i.page(Page::General, "settings", "", "Behaviour");
    i.page(Page::Log, "history", "", "Change log");
    i.page(Page::Scripts, "ahk autohotkey", "", "Ahk folder");
    i.page(Page::Help, "what modules do", "", "Basics");
    home(&mut i);
    modules(&mut i);
    swaps_page(&mut i);
    keybinds(&mut i);
    overlay(&mut i);
    crosshair(&mut i);
    general(&mut i);
    log_page(&mut i);
    i.on(Page::Scripts, Tab::None);
    i.card("Ahk folder", "autohotkey", &[]);
    i.rows(
        "Ahk folder",
        &[("Scripts", "ahk autohotkey reload folder add")],
        &[],
    );
    i.card("AHK scripts", "autohotkey start stop", &[]);
    for script in &snapshot.scripts {
        i.rows("AHK scripts", &[(&script.name, "ahk script")], &[]);
    }
    i.on(Page::Help, Tab::None);
    i.card("Basics", "help how loadout swap overlay eye", &[]);
    for group in ModuleGroup::ALL {
        i.card(group.label(), "help", &[]);
        for module in group.modules() {
            i.rows(group.label(), &[(module.label(), "help what it does")], &[]);
        }
    }
    i.entries
}

fn home(i: &mut Index) {
    i.on(Page::Home, Tab::None);
    let rates: &[_] = &[("", "Live traffic")];
    i.card("Now playing", "spotify music track", rates);
    i.card("Live traffic", "rates speed 3074 27k 30k 7500", &[]);
    i.card("Instance", "server activity", &[]);
    i.rows(
        "Instance",
        &[
            ("Current instance", "server"),
            ("Server", ""),
            ("Time", "activity duration"),
            ("Activity and fireteam", "bungie api set up"),
        ],
        &[],
    );
    let instance: &[_] = &[("", "Instance")];
    i.card("Bungie", "api", instance);
    i.rows(
        "Bungie",
        &[
            ("Connection", "refresh api"),
            ("Activity", ""),
            ("Fireteam", "players"),
            ("Recent runs", "history completed"),
        ],
        instance,
    );
    for group in ModuleGroup::ALL {
        i.card(group.label(), "modules", &[]);
        for module in group.modules() {
            let words = match module.label() {
                "Game Pause" => "freeze turn on off",
                _ => "module turn on off",
            };
            i.rows(group.label(), &[(module.label(), words)], &[]);
        }
    }
}

fn modules(i: &mut Index) {
    i.on(Page::Modules, Tab::None);
    let hold: &[_] = &[
        ("Buffering", "hold blocked packets, replay on untick"),
        ("Auto resync", ""),
    ];
    i.card("3074", "", &[]);
    i.rows("3074", hold, &[]);
    i.rows(
        "3074",
        &[
            ("DL Slow gap", "time between incoming packets"),
            ("UL Slow gap", "time between outgoing packets"),
        ],
        &[],
    );
    i.card("27K", "", &[]);
    i.rows("27K", hold, &[]);
    i.card("7500", "", &[]);
    i.rows(
        "7500",
        &[
            ("Auto untick", "turns itself off after"),
            ("Release before error", "server resets the connection"),
            ("Smooth release", "while aiming mouse"),
            ("75 Damage untick", "inventory key"),
        ],
        &[],
    );
    i.card("30K", "", &[]);
    i.rows(
        "30K",
        &[
            ("Replay held packets", "on untick"),
            ("Auto untick", "turns itself off after"),
            ("Rate limit", "speed 30k"),
            ("Slow delay", "late incoming traffic"),
        ],
        &[],
    );
    i.card("RON 30K", "", &[]);
    i.rows(
        "RON 30K",
        &[("Trigger size", "packet flushes"), ("Tolerance", "bytes")],
        &[],
    );
    i.card("Auto Join", "", &[]);
    i.rows(
        "Auto Join",
        &[
            ("Start size", "packet"),
            ("Start tolerance", "bytes"),
            ("End size", "packet"),
            ("End tolerance", "bytes"),
            ("Untick delay", "after the end packet"),
        ],
        &[],
    );
    i.card("Load manipulation", "", &[]);
    i.rows(
        "Load manipulation",
        &[
            ("Duration", "packets delayed"),
            ("Auto on every load", "without its bind"),
            ("Let keepalives through", "resync"),
        ],
        &[],
    );
    i.card("Dialogue skip", "", &[]);
    i.rows(
        "Dialogue skip",
        &[
            ("Auto on every load", "without its bind"),
            ("Trigger", "packet screen black"),
            ("Packet size", "30k dialogue"),
            ("Packet tolerance", "bytes"),
            ("Load delay", "before watching"),
            ("Black level", "screen colour"),
            ("Black readings", "screen"),
            ("Watch window", "after a load starts"),
            ("Trigger delay", "before the swap"),
            ("Auto focus", "bring destiny to the front"),
            ("Focus timeout", "gives up"),
        ],
        &[],
    );
    i.card("GroundSkate", "macro", &[]);
    i.rows(
        "GroundSkate",
        &[
            ("Swap to sword", "power weapon"),
            ("Swap off sword", "change weapon"),
            ("Swap off to", "kinetic energy"),
        ],
        &[],
    );
    i.card("Wish Wall", "macro last wish", &[]);
    i.rows(
        "Wish Wall",
        &[
            ("Wish", ""),
            ("Sensitivity", "mouse"),
            ("Speed", "per shot"),
            ("Step on plate", ""),
        ],
        &[],
    );
    i.card("75 Damage", "macro duality lorentz driver", &[]);
    i.rows(
        "75 Damage",
        &[("Duality and Lorentz Driver", "gun recognised bungie")],
        &[],
    );
    for gun in Gun::ALL {
        let name = format!("Own picture of {}", gun.label());
        i.rows("75 Damage", &[(&name, "gun capture")], &[]);
    }
    i.card("Destiny's keys", "game keys controls", &[]);
    for key in GameKey::GROUND_SKATE.into_iter().chain(GameKey::WISH_WALL) {
        i.rows("Destiny's keys", &[(key.label(), "game key bind")], &[]);
    }
    for port in Port::ALL {
        let card = format!("Size filter {}", port.label());
        i.card(&card, "packets delay", &[]);
        i.rows(
            &card,
            &[
                ("Size filter", "delays packets in a size range"),
                ("Smallest size", "bytes"),
                ("Largest size", "bytes"),
                ("Invert", "outside the range"),
                ("Shortest delay", "random time"),
                ("Longest delay", "random time"),
            ],
            &[],
        );
    }
}

fn swaps_page(i: &mut Index) {
    i.on(Page::Swaps, Tab::Swaps(swaps::Tab::Sequence));
    i.rows("", &[("Swap profiles", "loadout skip")], &[]);
    i.card("Trigger", "swap", &[]);
    i.rows(
        "Trigger",
        &[
            ("Swap bind", "hotkey keybind"),
            ("End on", "swaps time sent"),
            ("Swap count", "number"),
            ("Swap time", "duration"),
            ("Sent loadouts", "number"),
            ("Click delay", "mouse"),
            ("Advanced delay", "timer"),
            ("Swap counter", ""),
            ("Watch point", "screen pixel colour capture"),
        ],
        &[],
    );
    i.card("Order & ending", "swap", &[]);
    i.rows(
        "Order & ending",
        &[
            ("Order", "slots custom"),
            ("Ending loadout", ""),
            ("Reserve ending", ""),
            ("Close inventory", ""),
            ("At most", "time limit"),
            ("Custom order", "slot numbers"),
        ],
        &[],
    );
    i.needs("Swap count", Needs::End(SwapEnd::Swaps));
    i.needs("Swap time", Needs::End(SwapEnd::Time));
    i.needs("Sent loadouts", Needs::End(SwapEnd::Sent));
    i.needs("At most", Needs::End(SwapEnd::Sent));
    i.needs("Custom order", Needs::CustomOrder);
    i.card("Loadouts", "slots", &[]);

    i.on(Page::Swaps, Tab::Swaps(swaps::Tab::Ports));
    i.card("Hold during swap", "ports block", &[]);
    let ports = [
        ("3074 UL", "damage buffs progress"),
        ("3074 DL", "incoming"),
        ("27K UL", "players positions"),
        ("27K DL", "incoming"),
        ("Auto disable buffering", "drops blocked packets"),
    ];
    i.rows("Hold during swap", &ports, &[]);
    for name in ["Hold during swap"].into_iter().chain(ports.map(|p| p.0)) {
        i.needs(name, Needs::Numbered);
    }

    i.on(Page::Swaps, Tab::Swaps(swaps::Tab::Timing));
    i.card("Timing", "delays swap pace speed", &[]);
    i.rows(
        "Timing",
        &[
            ("Next click", "sent confirmed timer pace"),
            ("Inventory settle", "wait after the inventory key"),
            ("Loadout settle", "wait before the first click"),
            ("UL untick delay", "uploads held"),
            ("DL extra delay", "downloads held"),
            ("Inventory key", "destiny keybind"),
            ("Loadout menu key", "destiny keybind"),
            ("Hover confirm", "slot border white"),
            ("Equip confirm", "slot flashes white"),
            ("Click length", "mouse held"),
            ("Ending clicks", "ending loadout"),
            ("Watch tolerance", "watch point colour"),
        ],
        &[],
    );

    i.on(Page::Swaps, Tab::Swaps(swaps::Tab::Advanced));
    i.card("Loadout positions", "advanced detection slots", &[]);
    i.rows(
        "Loadout positions",
        &[
            ("Test detection", "find slots"),
            ("Last found", "slots"),
            ("Captured by hand", "clear all points"),
        ],
        &[],
    );
    i.card("By hand", "capture points slots mouse", &[]);
    i.rows("By hand", &[("Capture all", "points slots")], &[]);
}

fn keybinds(i: &mut Index) {
    i.on(Page::Keybinds, Tab::None);
    i.rows("", &[("Keybind profiles", "hotkey rename new")], &[]);
    for (title, actions) in BindAction::sections() {
        i.card(title, "hotkey keybind", &[]);
        for action in actions {
            i.rows(title, &[(action.label(), "hotkey keybind")], &[]);
        }
    }
}

fn overlay(i: &mut Index) {
    i.on(Page::Overlay, Tab::None);
    i.card("Widgets", "hud", &[]);
    i.rows(
        "Widgets",
        &[
            ("Overlay", "show hide eye"),
            ("Activity timer", "time in the current activity"),
            ("Net monitor", "live rates 3074 27k 30k fps"),
            ("First input timer", "arm bind"),
            ("Run timer", "instance"),
            ("Personal best", "clear finish restart run timer"),
            ("Inputs", "keys mouse clips key display"),
            ("Now playing", "spotify music track"),
            ("Macro status", "swaps running macros"),
            ("Notifications", "messages"),
            ("Positions", "edit drag move widgets"),
        ],
        &[],
    );
    let inputs: &[_] = &[("Widgets", "Inputs")];
    i.card("Inputs", "keys mouse key display", inputs);
    i.rows(
        "Inputs",
        &[
            ("Layout", "wasd destiny full keyboard"),
            ("Mouse pad", "movement"),
            ("Wheel", "mouse scroll"),
            ("Pad sensitivity", "mouse"),
            ("Transitions", "fades"),
            ("Key to rename", "own label"),
            ("Its label", "own key name"),
        ],
        &[("", "Inputs"), ("Widgets", "Inputs")],
    );
    let playing: &[_] = &[("Widgets", "Now playing")];
    i.card("Now playing", "spotify music", playing);
    i.rows(
        "Now playing",
        &[
            ("Cover", "spotify album art"),
            ("Progress bar", "spotify"),
            ("Hide while paused", "spotify"),
        ],
        playing,
    );
    i.card("Module badges", "icons", &[]);
    i.rows(
        "Module badges",
        &[
            ("Module badges", "show"),
            ("Position", "default custom"),
            ("Show inactive modules", "dimmed"),
            ("Icons", "port numbers"),
            ("Direction arrows", "upload download"),
            ("Active time", "seconds"),
        ],
        &[],
    );
    i.card("Widget look", "style", &[]);
    i.rows(
        "Widget look",
        &[
            ("Widget", "choose"),
            ("Widget size", "scale"),
            ("Widget opacity", "transparency"),
            ("Widget colour", "color"),
            ("Widget background", "color"),
            ("Default look", "reset position"),
        ],
        &[],
    );
    i.card("Look", "style", &[]);
    i.rows(
        "Look",
        &[
            ("Overlay colour", "color texts icons"),
            ("Overlay background", "color"),
            ("Background opacity", "transparency"),
            ("App icon", "corner"),
        ],
        &[],
    );
    i.card("Visibility", "", &[]);
    i.rows(
        "Visibility",
        &[
            ("Always visible", "destiny not in front"),
            ("Hide from recordings", "screenshots streams obs capture"),
        ],
        &[],
    );
}

fn crosshair(i: &mut Index) {
    i.on(Page::Crosshair, Tab::None);
    i.card("Crosshair", "reticle", &[]);
    i.rows(
        "Crosshair",
        &[
            ("Show crosshair", "over destiny"),
            ("Hide in menus", "mouse pointer"),
        ],
        &[],
    );
    i.card("Look", "crosshair", &[]);
    i.rows(
        "Look",
        &[
            ("Style", "dot plus custom crosshair"),
            ("Color", "colour crosshair"),
            ("Outline", "crosshair edge"),
        ],
        &[],
    );
    i.card("Size", "crosshair", &[]);
    i.rows(
        "Size",
        &[
            ("Size", "crosshair pixels"),
            ("Thickness", "crosshair"),
            ("Gap", "crosshair"),
            ("Opacity", "crosshair transparency"),
        ],
        &[],
    );
    i.card("Preview", "crosshair", &[]);
    i.card("Custom image", "crosshair png browse drop", &[]);
}

fn general(i: &mut Index) {
    i.on(Page::General, Tab::None);
    i.card("Behaviour", "", &[]);
    i.rows(
        "Behaviour",
        &[("Background binds", "hotkey keybind unfocused")],
        &[],
    );
    i.card("Appearance", "theme", &[]);
    i.rows(
        "Appearance",
        &[
            ("Accent colour", "color theme"),
            ("Background colour", "color window"),
            ("Background image", "picture wallpaper"),
            ("Image fit", "layover resize"),
            ("Tick sound", "audio wav mp3"),
            ("Volume", "tick sound"),
            ("Badge icon", "custom image module"),
        ],
        &[],
    );
    i.card("Bungie", "api key", &[]);
    i.rows(
        "Bungie",
        &[
            ("Bungie lookups", "api key activity fireteam"),
            ("Bungie name", "api"),
            ("Get a key", "api key env"),
        ],
        &[],
    );
    i.card("Backups", "config restore", &[]);
    i.rows(
        "Backups",
        &[("Config backup", "settings restore create folder")],
        &[],
    );
}

fn log_page(i: &mut Index) {
    i.on(Page::Log, Tab::Log(log::Tab::Log));
    i.rows(
        "",
        &[
            ("Change log", "what was turned on and off"),
            ("Test log", "file debug folder"),
            ("Pause traffic handling", "fps lag performance"),
            ("Log filter", "port clear"),
        ],
        &[],
    );
    i.on(Page::Log, Tab::Log(log::Tab::Stats));
    i.rows("", &[("Reset stats", "statistics")], &[]);
    for port in Port::ALL {
        for label in [
            "Downloaded",
            "Uploaded",
            "Peak speed",
            "Packets",
            "Held",
            "Dropped",
        ] {
            let card = port.label();
            i.add(
                label,
                card,
                "statistics",
                vec![target(card, label), target("", "Reset stats")],
            );
        }
    }
    i.on(Page::Log, Tab::Log(log::Tab::Crashes));
    i.rows("", &[("Crash logs", "crashes error")], &[]);
}

// ---- Matching ----

/// Lower case without spaces and dashes, so that `ground skate` finds
/// `GroundSkate`.
fn normal(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// The entries that have every word: first those whose name starts with what was
/// typed, then those with a word that does, then the rest.
pub fn search(entries: &[Entry], query: &str) -> Vec<usize> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(normal)
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let whole = words.concat();
    let mut found: Vec<(u8, usize)> = Vec::new();
    for (index, e) in entries.iter().enumerate() {
        let all = [&e.name, &e.section, e.page.title(), e.tab.title(), e.words]
            .map(normal)
            .join(" ");
        if !words.iter().all(|word| all.contains(word)) {
            continue;
        }
        let parts: Vec<&str> = e.name.split([' ', '-']).collect();
        let starts = |from: usize| normal(&parts[from..].concat()).starts_with(&whole);
        let rank = if starts(0) {
            0
        } else if (1..parts.len()).any(starts) {
            1
        } else {
            2
        };
        found.push((rank, index));
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, index)| index).collect()
}

// ---- The field and the results ----

#[derive(Default)]
pub struct State {
    pub open: bool,
    query: String,
    /// The result that Enter opens.
    selected: usize,
    /// It was chosen with the keys and has to be scrolled to.
    moved: bool,
    /// The index, while the search is open.
    entries: Vec<Entry>,
    /// Where the field is, if it is in the sidebar.
    field: Option<Rect>,
}

impl State {
    fn close(&mut self) {
        *self = Self::default();
    }
}

fn field_id() -> Id {
    Id::unique("search field")
}

pub fn open(
    ctx: &Context,
    ui: &mut UiState,
    snapshot: &AppSnapshot,
    commands: &mut Vec<UiCommand>,
) {
    // What is typed must not become a keybind.
    if ui.capture.take().is_some() {
        commands.push(UiCommand::CancelCapture);
    }
    if !ui.search.open {
        ui.search.open = true;
        ui.search.entries = index(snapshot);
        ctx.data_mut(|d| d.remove::<Shared>(flash_id()));
    }
    ctx.memory_mut(|m| m.request_focus(field_id()));
    ctx.request_repaint();
}

/// Ctrl+F. Call before anything else reads the keys.
pub fn shortcut(
    ctx: &Context,
    ui: &mut UiState,
    snapshot: &AppSnapshot,
    commands: &mut Vec<UiCommand>,
) {
    let editing = !ui.search.open && ctx.text_edit_focused();
    if ui.capture.is_none()
        && !editing
        && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F))
    {
        open(ctx, ui, snapshot, commands);
    }
}

fn edit(ui: &mut Ui, rect: Rect, state: &mut State) {
    let response = ui.put(
        rect,
        TextEdit::singleline(&mut state.query)
            .id(field_id())
            .font(ui_font(13.0))
            .text_color(TEXT)
            .hint_text("Search")
            .frame(Frame::NONE)
            .char_limit(40),
    );
    if response.changed() {
        state.selected = 0;
        state.moved = true;
    }
    if !response.has_focus() && !ui.input(|i| i.pointer.any_down()) {
        response.request_focus();
    }
}

/// The field or the button for it in the sidebar. Returns true if it was
/// clicked while the search was closed.
pub fn button(ui: &mut Ui, rect: Rect, collapsed: bool, state: &mut State, accent: Accent) -> bool {
    let response = click_area(
        ui,
        ui.scope_id().with("search"),
        rect,
        !state.open || collapsed,
    );
    let lit = state.open || response.hovered();
    let fill = if lit { FIELD_HOVER } else { FIELD };
    ui.painter().rect_filled(rect, 10.0, fill);
    let at = rect.left_center() + vec2(19.0, 0.0);
    let color = if lit { VALUE } else { accent.readable(ICON) };
    Icon::Search.paint(ui.painter(), at, 1.0, color);
    state.field = (!collapsed).then_some(rect);
    if !collapsed {
        if state.open {
            let space = Rect::from_min_max(pos2(rect.left() + 36.0, rect.top() + 10.0), rect.max);
            edit(ui, space.with_max_x(rect.right() - 4.0), state);
        } else {
            let at = rect.left_center() + vec2(43.0, 0.0);
            text(
                ui.painter(),
                at,
                Align2::LEFT_CENTER,
                "Search",
                ui_font(13.0),
                SEGMENT,
            );
        }
    }
    let clicked = if collapsed {
        response.on_hover_text("Search (Ctrl+F)").clicked()
    } else {
        response.clicked()
    };
    clicked && !state.open
}

/// The list of results beside the sidebar. Returns the chosen one and closes.
pub fn popup(ctx: &Context, at: egui::Pos2, state: &mut State, accent: Accent) -> Option<Entry> {
    if !state.open {
        return None;
    }
    let collapsed = state.field.is_none();
    let key = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    if key(Key::Escape) || ctx.input(|i| i.key_pressed(Key::Tab)) {
        state.close();
        ctx.request_repaint();
        return None;
    }
    let mut results = search(&state.entries, &state.query);
    let mut chosen = None;
    if !results.is_empty() {
        let last = results.len() - 1;
        if key(Key::ArrowDown) {
            state.selected = (state.selected + 1).min(last);
            state.moved = true;
        }
        if key(Key::ArrowUp) {
            state.selected = state.selected.saturating_sub(1);
            state.moved = true;
        }
        state.selected = state.selected.min(last);
        if key(Key::Enter) {
            chosen = Some(results[state.selected]);
        }
    }

    let mut inside = state.field;
    if collapsed || !state.query.trim().is_empty() {
        let area = egui::Area::new(Id::unique("search popup"))
            .order(Order::Foreground)
            .fixed_pos(at)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, DROP_BORDER))
                    .corner_radius(10.0)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.set_width(POPUP_WIDTH);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        if collapsed {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(POPUP_WIDTH, 30.0), Sense::hover());
                            ui.painter().rect_filled(rect, 7.0, FIELD);
                            edit(ui, rect.shrink2(vec2(10.0, 6.0)), state);
                            // Typing changes what is listed below.
                            results = search(&state.entries, &state.query);
                        }
                        if !state.query.trim().is_empty() {
                            rows(ui, state, &results, accent, &mut chosen);
                        }
                    });
            });
        let popup = area.response.rect;
        inside = Some(popup);
    }

    let outside = ctx.input(|i| {
        let pressed = i.events.iter().find_map(|e| match e {
            Event::PointerButton {
                pos, pressed: true, ..
            } => Some(*pos),
            _ => None,
        });
        pressed.is_some_and(|pos| {
            let in_field = state.field.is_some_and(|r| r.contains(pos));
            !in_field && !inside.is_some_and(|r| r.contains(pos))
        })
    });
    let entry = chosen.map(|index| state.entries[index].clone());
    if entry.is_some() || outside {
        state.close();
        ctx.request_repaint();
    }
    entry
}

fn rows(
    ui: &mut Ui,
    state: &mut State,
    results: &[usize],
    accent: Accent,
    chosen: &mut Option<usize>,
) {
    if results.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(POPUP_WIDTH, RESULT), Sense::hover());
        let at = rect.left_center() + vec2(10.0, 0.0);
        text(
            ui.painter(),
            at,
            Align2::LEFT_CENTER,
            "nothing found",
            ui_font(12.5),
            HINT,
        );
        return;
    }
    let height = results.len().min(VISIBLE) as f32 * RESULT;
    let mut area = egui::ScrollArea::vertical()
        .id_salt("search results")
        .max_height(height)
        .min_scrolled_height(height);
    // Where the list is scrolled to.
    let offset_id = Id::unique("search offset");
    if std::mem::take(&mut state.moved) {
        let offset: f32 = ui.data(|d| d.get_temp(offset_id)).unwrap_or_default();
        let top = state.selected as f32 * RESULT;
        area = area.vertical_scroll_offset(offset.clamp((top + RESULT - height).max(0.0), top));
    }
    let output = area.show_rows(ui, RESULT, results.len(), |ui, range| {
        for n in range {
            let entry = &state.entries[results[n]];
            let (rect, response) =
                ui.allocate_exact_size(vec2(POPUP_WIDTH, RESULT), Sense::click());
            if response.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                state.selected = n;
            }
            let active = n == state.selected;
            if active {
                ui.painter().rect_filled(rect, 7.0, FIELD_HOVER);
            }
            let left = rect.left_center() + vec2(10.0, 0.0);
            let width = rect.width() - 20.0;
            text_elided(
                ui.painter(),
                left - vec2(0.0, 7.0),
                width,
                &entry.name,
                ui_font(13.0),
                if active { accent.main } else { TEXT },
            );
            text_elided(
                ui.painter(),
                left + vec2(0.0, 9.0),
                width,
                &entry.path(),
                ui_font(10.5),
                HINT,
            );
            if response.clicked() {
                *chosen = Some(results[n]);
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(offset_id, output.state.clamped_offset().y));
}

/// Goes to what was chosen.
pub fn go(ctx: &Context, ui: &mut UiState, settings: &limiter_model::Settings, entry: Entry) {
    ui.page = entry.page;
    match entry.tab {
        Tab::None => {}
        Tab::Log(tab) => ui.log.tab = tab,
        Tab::Swaps(tab) => {
            ui.swaps.tab = tab;
            let fits = |id: SwapProfileId| {
                let profile = settings.swaps.get(id);
                match entry.needs {
                    Needs::Nothing => true,
                    Needs::Numbered => id != SwapProfileId::Skip,
                    Needs::End(end) => profile.end_on == end,
                    Needs::CustomOrder => profile.order == SwapOrder::Custom,
                }
            };
            if !fits(ui.swaps.profile) {
                if let Some(id) = SwapProfileId::ALL.into_iter().find(|id| fits(*id)) {
                    ui.swaps.profile = id;
                }
            }
        }
    }
    let flash = Flash {
        page: entry.page,
        found: vec![None; entry.targets.len()],
        targets: entry.targets,
        ..Flash::default()
    };
    ctx.data_mut(|d| d.insert_temp(flash_id(), Arc::new(Mutex::new(flash))));
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(query: &str) -> Vec<String> {
        let entries = index(&AppSnapshot::default());
        search(&entries, query)
            .into_iter()
            .map(|i| entries[i].name.clone())
            .collect()
    }

    #[test]
    fn spaces_dashes_and_case_do_not_matter() {
        for query in ["groundskate", "ground skate", "GROUND-SKATE"] {
            assert_eq!(names(query)[0], "GroundSkate", "{query}");
        }
        assert_eq!(names("75damage")[0], "75 Damage");
        assert!(names("27k").iter().any(|n| n == "27k UL"));
        for (query, name) in [
            ("fps", "Pause traffic handling"),
            ("spotify", "Now playing"),
            ("api key", "Bungie lookups"),
            ("hotkey", "Swap bind"),
            ("freeze", "Game Pause"),
            ("mouse", "Mouse pad"),
        ] {
            assert!(names(query).iter().any(|n| n == name), "{query}: {name}");
        }
        assert!(names("zzz").is_empty());
        assert!(names("  ").is_empty());
        // Every word has to be there.
        assert!(names("crosshair zzz").is_empty());
    }

    #[test]
    fn a_name_that_starts_with_it_comes_first_then_a_word_of_it() {
        let found = names("delay");
        let at = |name: &str| found.iter().position(|n| n == name).unwrap();
        // A word of the name, before one that only has it in its words.
        assert!(at("Click delay") < at("Timing"), "{found:?}");
        let found = names("sw");
        assert!(found[0].starts_with("Sw"), "{found:?}");
        let first_other = found.iter().position(|n| !n.starts_with("Sw")).unwrap();
        assert!(
            found[first_other..].iter().all(|n| !n.starts_with("Sw")),
            "{found:?}"
        );
        // The order of the index is kept within each group.
        let found = names("wheel");
        assert_eq!(found[0], "Wheel");
    }

    #[test]
    fn the_flash_fades_in_and_out_twice() {
        assert!(strength(0.0) < 0.01);
        assert!(strength(FLASH / 4.0) > 0.99);
        assert!(strength(FLASH / 2.0) < 0.01);
        assert!(strength(FLASH * 0.75) > 0.99);
        assert!(strength(FLASH) < 0.01);
    }
}
