//! Loadout swap profiles. This page has its own fixed layout.

use eframe::egui::{vec2, Align2, Rect, Ui, Vec2};
use limiter_model::{
    FoundSlots, GameKey, KeyTarget, PixelPoint, PixelTarget, SwapEnd, SwapOrder, SwapPace,
    SwapProfile, SwapProfileId, UiCommand, SLOT_COUNT,
};

use super::{bind_field, Capture, Cx};
use crate::theme::*;
use crate::widgets::{
    accent_button_at, button_at, click_area, fixed_card, fixed_row, header, segmented_at, text,
    text_wrapped, Row, Unit, CARD_RADIUS,
};

/// Room for the result of the last swap, above the tabs.
const RESULT_SPACE: Vec2 = vec2(330.0, 82.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Sequence,
    Ports,
    Timing,
    QuickSwap,
    Advanced,
}

pub struct State {
    pub profile: SwapProfileId,
    pub tab: Tab,
}

impl Default for State {
    fn default() -> Self {
        Self {
            profile: SwapProfileId::Numbered(0),
            tab: Tab::Sequence,
        }
    }
}

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    profile_buttons(ui, cx);
    let tabs = cx.at(78.0, 140.0, 550.0, 28.0);
    segmented_at(
        ui,
        ui.scope_id().with("swap tab"),
        tabs,
        &mut cx.state.swaps.tab,
        &[
            ("Sequence", Tab::Sequence),
            ("Ports", Tab::Ports),
            ("Timing", Tab::Timing),
            ("QuickSwap", Tab::QuickSwap),
            ("Advanced", Tab::Advanced),
        ],
        true,
        cx.accent,
    );
    match cx.state.swaps.tab {
        Tab::Sequence => {
            trigger(ui, cx);
            ending(ui, cx);
            loadouts(ui, cx);
        }
        Tab::Ports => ports(ui, cx),
        Tab::Timing => timing(ui, cx),
        Tab::QuickSwap => quick_swap(ui, cx),
        Tab::Advanced => {
            advanced(ui, cx);
            loadouts(ui, cx);
        }
    }
}

/// Whether what the game sends on 30K sets the pace of the chosen profile.
fn paced(cx: &mut Cx<'_>) -> bool {
    profile(cx).pace != SwapPace::Fixed
}

fn profile<'a>(cx: &'a mut Cx<'_>) -> &'a mut SwapProfile {
    let id = cx.state.swaps.profile;
    cx.settings.swaps.get_mut(id)
}

fn profile_buttons(ui: &Ui, cx: &mut Cx<'_>) {
    let mut x = 78.0;
    for id in SwapProfileId::ALL {
        let width = if id == SwapProfileId::Skip {
            x += 6.0;
            58.0
        } else {
            40.0
        };
        let rect = cx.at(x, 64.0, width, 28.0);
        x += width + 6.0;
        let widget = ui.scope_id().with(("swap profile", id));
        let response = if cx.state.swaps.profile == id {
            accent_button_at(ui, widget, rect, &id.label(), cx.accent)
        } else {
            button_at(ui, widget, rect, &id.label(), true)
        };
        if response.clicked() && cx.state.swaps.profile != id {
            cx.state.swaps.profile = id;
            if cx.state.capture.take().is_some() {
                cx.send(UiCommand::CancelCapture);
            }
        }
    }
    let line = cx.origin + vec2(78.0, 116.0);
    if let Some(swap) = cx.snapshot.swap {
        let progress = swap.total.map_or_else(
            || swap.done.to_string(),
            |t| format!("{} of {t}", swap.done),
        );
        let label = format!(
            "Running {}: {progress} swaps",
            super::swap_profile_name(swap.profile)
        );
        let color = cx.accent.readable(cx.accent.main);
        text(
            ui.painter(),
            line,
            Align2::LEFT_CENTER,
            &label,
            ui_font(11.5),
            color,
        );
        let stop = cx.at(638.0, 101.0, 84.0, 28.0);
        if button_at(ui, ui.scope_id().with("stop swap"), stop, "Stop", true).clicked() {
            cx.send(UiCommand::StopSwap);
        }
    } else if cx.state.swaps.profile == SwapProfileId::Skip {
        text(
            ui.painter(),
            line,
            Align2::LEFT_CENTER,
            "Dialogue Skip runs this profile.",
            ui_font(11.5),
            cx.accent.readable(HINT),
        );
    }
    if cx.snapshot.swap.is_none() {
        last_result(ui, cx);
    }
}

/// How the last swap went, with all its numbers, beside the profiles.
fn last_result(ui: &Ui, cx: &Cx<'_>) {
    let Some(result) = &cx.snapshot.swap_result else {
        return;
    };
    let color = if result.good {
        cx.accent.readable(VALUE)
    } else {
        cx.accent.readable(WARNING)
    };
    let text = format!("{}: {}", result.name, result.text);
    let galley = ui
        .painter()
        .layout(text, ui_font(10.5), color, RESULT_SPACE.x);
    let top = 97.0 - galley.size().y / 2.0;
    let at = cx.origin + vec2(392.0, top.max(97.0 - RESULT_SPACE.y / 2.0));
    ui.painter().galley(at, galley, color);
}

/// Why a setting is greyed out, see [`SwapPace::Fixed`].
const TIMER_ONLY: &str = "only with the timer";

/// Rows on a 32-point pitch inside one of the two upper cards.
fn compact_row<'u>(ui: &'u mut Ui, cx: &Cx<'_>, x: f32, index: usize, label: &str) -> Row<'u> {
    hinted_row(ui, cx, x, index, label, "", true)
}

fn hinted_row<'u>(
    ui: &'u mut Ui,
    cx: &Cx<'_>,
    x: f32,
    index: usize,
    label: &str,
    hint: &str,
    on: bool,
) -> Row<'u> {
    let rect = cx.at(x, 212.0 + 32.0 * index as f32, 316.0, 32.0);
    let mut row = fixed_row(ui, cx.accent, rect, false, label, hint, on);
    row.control = Some(vec2(140.0, 24.0));
    row
}

fn trigger(ui: &mut Ui, cx: &mut Cx<'_>) {
    let x = 78.0;
    let id = cx.state.swaps.profile;
    fixed_card(ui, cx.at(x, 176.0, 316.0, 268.0), "Trigger");
    let mut row = compact_row(ui, cx, x, 0, "Swap bind");
    bind_field(&mut row, cx, KeyTarget::Swap(id), "No keybind");
    compact_row(ui, cx, x, 1, "End on").segmented(
        &mut profile(cx).end_on,
        &[
            ("Swaps", SwapEnd::Swaps),
            ("Time", SwapEnd::Time),
            ("Sent", SwapEnd::Sent),
        ],
    );
    match profile(cx).end_on {
        SwapEnd::Swaps => compact_row(ui, cx, x, 2, "Swap count").value(
            &mut profile(cx).swap_count,
            Unit::None,
            None,
        ),
        SwapEnd::Time => compact_row(ui, cx, x, 2, "Swap time").value(
            &mut profile(cx).duration_ms,
            Unit::Millis,
            None,
        ),
        SwapEnd::Sent => compact_row(ui, cx, x, 2, "Sent loadouts").value(
            &mut profile(cx).sent_count,
            Unit::None,
            None,
        ),
    }
    let paced = paced(cx);
    let hint = if paced { "at least" } else { "" };
    hinted_row(ui, cx, x, 3, "Click delay", hint, true).value(
        &mut profile(cx).click_delay_ms,
        Unit::Millis,
        None,
    );
    let hint = if paced { TIMER_ONLY } else { "" };
    hinted_row(ui, cx, x, 4, "Advanced delay", hint, !paced)
        .toggle(&mut profile(cx).advanced_delay);
    compact_row(ui, cx, x, 5, "Swap counter").toggle(&mut profile(cx).swap_counter);

    let capture = Capture::Pixel(PixelTarget::WatchPoint { profile: id });
    let label = if cx.state.capture == Some(capture) {
        "Press F2..."
    } else {
        "Capture"
    };
    let point = profile(cx).watch_point;
    let mut row = compact_row(ui, cx, x, 6, "Watch point");
    let response = row.button(label);
    if let Some(point) = point {
        // The captured colour, next to the button.
        let (rect, _) = row.place(vec2(12.0, 12.0));
        row.ui
            .painter()
            .circle_filled(rect.center(), 5.0, color(point.color));
    }
    let tip = format!(
        "Screen pixel that changes colour on a gear swap\n{}",
        point_text(point)
    );
    if response.on_hover_text(tip).clicked() {
        cx.toggle_capture(capture);
    }
}

fn ending(ui: &mut Ui, cx: &mut Cx<'_>) {
    let x = 406.0;
    fixed_card(ui, cx.at(x, 176.0, 316.0, 268.0), "Order & ending");
    compact_row(ui, cx, x, 0, "Order").segmented(
        &mut profile(cx).order,
        &[("Slots", SwapOrder::Slots), ("Custom", SwapOrder::Custom)],
    );
    compact_row(ui, cx, x, 1, "Ending loadout").value(
        &mut profile(cx).ending_loadout,
        Unit::None,
        Some("off"),
    );
    compact_row(ui, cx, x, 2, "Reserve ending").toggle(&mut profile(cx).reserve_ending);
    compact_row(ui, cx, x, 3, "Close inventory").toggle(&mut profile(cx).close_inventory);
    if profile(cx).end_on == SwapEnd::Sent {
        compact_row(ui, cx, x, 6, "At most").value(&mut profile(cx).at_most_ms, Unit::Millis, None);
    }
    if profile(cx).order == SwapOrder::Custom {
        let current = profile(cx)
            .custom_order
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let shown = if current.is_empty() {
            "e.g. 13 14 17"
        } else {
            &current
        };
        let mut row = compact_row(ui, cx, x, 4, "Custom order");
        if let Some(text) = row.text_field(180.0, shown, &current) {
            profile(cx).custom_order = parse_order(&text);
        }
        text(
            ui.painter(),
            cx.origin + vec2(x + 14.0, 372.0),
            Align2::LEFT_CENTER,
            "Slot numbers in click order. A slot can repeat.",
            ui_font(11.0),
            HINT,
        );
    }
}

/// The same for every swap profile.
fn quick_swap(ui: &mut Ui, cx: &mut Cx<'_>) {
    fixed_card(ui, cx.at(78.0, 176.0, 644.0, 120.0), "Quick open");
    let hint = "open your loadouts whenever you open the inventory";
    wide_row(ui, cx, 0, "Quick open", hint, true).toggle(&mut cx.settings.swaps.quick_open.enabled);
    let on = cx.settings.swaps.quick_open.enabled;
    let hint = "wait before pressing the loadout menu key";
    wide_row(ui, cx, 1, "Inventory open delay", hint, on).value(
        &mut cx.settings.swaps.quick_open.delay_ms,
        Unit::Millis,
        None,
    );

    fixed_card(ui, cx.at(78.0, 308.0, 644.0, 324.0), "QuickSwap");
    let rect = cx.at(78.0, 344.0, 644.0, 40.0);
    let hint = "wait for the inventory to open before clicking";
    fixed_row(ui, cx.accent, rect, false, "Settle delay", hint, true).value(
        &mut cx.settings.swaps.quick_swap.settle_ms,
        Unit::Millis,
        None,
    );
    for index in 0..SLOT_COUNT {
        let (column, row) = ((index % 4) as f32, (index / 4) as f32);
        let rect = cx.at(90.0 + 155.0 * column, 392.0 + 42.0 * row, 145.0, 36.0);
        let target = KeyTarget::QuickSwap(index as u8);
        let slot = &mut cx.settings.swaps.quick_swap.slots[index];
        // The bind field is added later, so it wins clicks over the cell.
        let response = click_area(ui, ui.scope_id().with(("quick swap", index)), rect, true);
        if response.clicked() {
            slot.enabled = !slot.enabled;
        }
        let (fill, dot, number) = if slot.enabled {
            (FIELD, cx.accent.main, TEXT)
        } else {
            (SLOT_OFF, DOT_OFF, HINT)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 8.0, fill);
        painter.circle_filled(rect.left_center() + vec2(14.0, 0.0), 3.0, dot);
        painter.text(
            rect.left_center() + vec2(24.0, 0.0),
            Align2::LEFT_CENTER,
            index + 1,
            mono(12.0),
            number,
        );
        let mut field = fixed_row(ui, cx.accent, rect, false, "", "", true);
        field.control = Some(vec2(82.0, 24.0));
        bind_field(&mut field, cx, target, "No bind");
    }
    text(
        ui.painter(),
        cx.origin + vec2(92.0, 616.0),
        Align2::LEFT_CENTER,
        "Click a loadout to switch its bind on. Its position is found automatically.",
        ui_font(11.0),
        HINT,
    );
}

fn parse_order(text: &str) -> Vec<u8> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .filter(|n| (1..=SLOT_COUNT as u8).contains(n))
        .collect()
}

fn point_text(point: Option<PixelPoint>) -> String {
    point.map_or_else(
        || "Not set yet".to_owned(),
        |p| format!("Captured at {}, {}", p.x, p.y),
    )
}

/// What a swap finds on the screen, and the points captured by hand. Nobody
/// needs any of this unless the slots are not recognised.
fn advanced(ui: &mut Ui, cx: &mut Cx<'_>) {
    fixed_card(ui, cx.at(78.0, 176.0, 644.0, 268.0), "Loadout positions");
    let help = "Every swap finds the loadouts on the screen by itself, so nothing has to be set \
                here. Test detection opens the loadout page in Destiny once and says what was \
                found. It never clicks.";
    let at = cx.origin + vec2(92.0, 210.0);
    text_wrapped(ui.painter(), at, 460.0, help, ui_font(11.5), HINT);

    let search = cx.snapshot.slot_search.as_ref();
    let running = search.is_some_and(|search| search.running);
    let (label, command) = if running {
        ("Stop test", UiCommand::StopFindSlots)
    } else {
        ("Test detection", UiCommand::FindSlots)
    };
    let button = cx.at(576.0, 214.0, 132.0, 28.0);
    let id = ui.scope_id().with("test detection");
    if button_at(ui, id, button, label, true).clicked() {
        cx.send(command);
    }
    if let Some(search) = search {
        let color = match (search.running, search.failed) {
            (true, _) => cx.accent.main,
            (false, true) => WARNING,
            (false, false) => VALUE,
        };
        let at = cx.origin + vec2(92.0, 262.0);
        text_wrapped(ui.painter(), at, 616.0, &search.text, ui_font(11.5), color);
    }

    let found = cx.settings.swaps.found_slots.as_ref();
    let hint = found.map_or_else(|| "nothing yet".to_owned(), found_text);
    let rect = cx.at(78.0, 324.0, 644.0, 40.0);
    fixed_row(ui, cx.accent, rect, true, "Last found", &hint, true);

    let captured = |slot: &&mut limiter_model::LoadoutSlot| slot.point.is_some();
    let count = profile(cx).slots.iter_mut().filter(captured).count();
    let name = super::swap_profile_name(cx.state.swaps.profile);
    let hint = format!("{count} in {name}, only used if detection fails");
    let rect = cx.at(78.0, 364.0, 644.0, 40.0);
    let mut row = fixed_row(ui, cx.accent, rect, true, "Captured by hand", &hint, true);
    if row.button_if("Clear all", count > 0).clicked() {
        for slot in &mut profile(cx).slots {
            slot.point = None;
        }
    }
    text(
        ui.painter(),
        cx.origin + vec2(92.0, 424.0),
        Align2::LEFT_CENTER,
        "To clear only one, right-click its Edit button below.",
        ui_font(11.0),
        HINT,
    );
}

/// Such as `12 slots, 2 columns x 6 rows, in a window of 1920 x 1080`.
fn found_text(found: &FoundSlots) -> String {
    let (count, columns) = (found.points.len(), found.columns().max(1));
    let rows = count.div_ceil(columns);
    let (width, height) = (found.width, found.height);
    let of = |n: usize, name: &str| format!("{n} {name}{}", if n == 1 { "" } else { "s" });
    let (slots, columns, rows) = (of(count, "slot"), of(columns, "column"), of(rows, "row"));
    format!("{slots}, {columns} x {rows}, in a window of {width} x {height}")
}

/// Which loadouts to use. On the Advanced tab, also their captured points.
fn loadouts(ui: &Ui, cx: &mut Cx<'_>) {
    let id = cx.state.swaps.profile;
    let by_hand = cx.state.swaps.tab == Tab::Advanced;
    let card = cx.at(78.0, 456.0, 644.0, 300.0);
    let painter = ui.painter();
    painter.rect_filled(card, CARD_RADIUS, CARD);
    let title = if by_hand { "By hand" } else { "Loadouts" };
    header(painter, card.min + vec2(14.0, 19.5), title, HINT);
    let all = Capture::Pixel(PixelTarget::AllSlots { profile: id });
    let capturing_all = cx.state.capture == Some(all);
    let (note, color) = match (by_hand, capturing_all) {
        (true, true) => (
            "Press Shift+0 in game, then click slots 1 to 20",
            cx.accent.main,
        ),
        (true, false) => ("Only used if detection fails", HINT),
        (false, _) => (
            "Their positions are found automatically in every swap",
            HINT,
        ),
    };
    let at = card.min + vec2(110.0, 21.5);
    text(painter, at, Align2::LEFT_CENTER, note, ui_font(11.5), color);
    if by_hand {
        let start = cx.at(576.0, 463.0, 132.0, 28.0);
        let label = if capturing_all {
            "Stop capturing"
        } else {
            "Capture all"
        };
        if button_at(ui, ui.scope_id().with("all slots"), start, label, true).clicked() {
            cx.toggle_capture(all);
        }
    }

    for index in 0..SLOT_COUNT {
        let (column, row) = ((index % 4) as f32, (index / 4) as f32);
        let rect = cx.at(90.0 + 155.0 * column, 502.0 + 42.0 * row, 145.0, 36.0);
        // The Edit button is added later, so it wins clicks over the slot.
        let slot_response = click_area(ui, ui.scope_id().with(("slot", index)), rect, true);
        let slot = &mut profile(cx).slots[index];
        if slot_response.clicked() {
            slot.enabled = !slot.enabled;
        }
        let point = slot.point;
        let (fill, dot, number, font) = if slot.enabled {
            (FIELD, cx.accent.main, TEXT, mono_bold(12.0))
        } else {
            (SLOT_OFF, DOT_OFF, HINT, mono(12.0))
        };
        painter.rect_filled(rect, 8.0, fill);
        painter.circle_filled(rect.left_center() + vec2(16.0, 0.0), 3.0, dot);
        painter.text(
            rect.left_center() + vec2(28.0, 0.0),
            Align2::LEFT_CENTER,
            index + 1,
            font,
            number,
        );
        if !by_hand {
            continue;
        }
        if point.is_some() {
            let at = rect.left_center() + vec2(48.0, 0.5);
            painter.text(at, Align2::LEFT_CENTER, "by hand", ui_font(9.5), HINT);
        }
        let capture = Capture::Pixel(PixelTarget::Slot {
            profile: id,
            slot: index as u8,
        });
        let label = if cx.state.capture == Some(capture) {
            "F2..."
        } else {
            "Edit"
        };
        let edit = Rect::from_center_size(rect.right_center() - vec2(31.0, 0.0), vec2(46.0, 24.0));
        let response = button_at(ui, ui.scope_id().with(("edit", index)), edit, label, true);
        if response.secondary_clicked() {
            profile(cx).slots[index].point = None;
        }
        let mut tip = point_text(point);
        if point.is_some() {
            tip.push_str("\nRight-click to clear");
        }
        if response.on_hover_text(tip).clicked() {
            cx.toggle_capture(capture);
        }
    }
    let note = if by_hand {
        "Click a slot to include it. Edit: hover the slot in game, press F2."
    } else {
        "Click a slot to include it."
    };
    let at = card.min + vec2(14.0, 268.0);
    text(painter, at, Align2::LEFT_CENTER, note, ui_font(11.0), HINT);
}

/// A full-width row of the Ports and Timing cards.
fn wide_row<'u>(
    ui: &'u mut Ui,
    cx: &Cx<'_>,
    index: usize,
    label: &str,
    hint: &str,
    on: bool,
) -> Row<'u> {
    let rect = cx.at(78.0, 212.0 + 40.0 * index as f32, 644.0, 40.0);
    fixed_row(ui, cx.accent, rect, index > 0, label, hint, on)
}

fn ports(ui: &mut Ui, cx: &mut Cx<'_>) {
    if cx.state.swaps.profile == SwapProfileId::Skip {
        fixed_card(ui, cx.at(78.0, 176.0, 644.0, 72.0), "Hold during swap");
        text(
            ui.painter(),
            cx.origin + vec2(92.0, 226.0),
            Align2::LEFT_CENTER,
            "The Skip profile never holds ports.",
            ui_font(11.5),
            HINT,
        );
        return;
    }
    fixed_card(ui, cx.at(78.0, 176.0, 644.0, 240.0), "Hold during swap");
    wide_row(ui, cx, 0, "3074 UL", "damage, buffs and progress", true)
        .toggle(&mut profile(cx).port_3074);
    wide_row(ui, cx, 1, "3074 DL", "incoming 3074 traffic", true)
        .toggle(&mut profile(cx).port_3074_dl);
    wide_row(
        ui,
        cx,
        2,
        "27K UL",
        "player connections and positions",
        true,
    )
    .toggle(&mut profile(cx).port_27k);
    wide_row(ui, cx, 3, "27K DL", "incoming 27K traffic", true)
        .toggle(&mut profile(cx).port_27k_dl);
    let hint = "drops blocked packets instead of replaying them";
    wide_row(ui, cx, 4, "Auto disable buffering", hint, true)
        .toggle(&mut profile(cx).disable_buffering);
}

fn timing(ui: &mut Ui, cx: &mut Cx<'_>) {
    fixed_card(ui, cx.at(78.0, 176.0, 644.0, 520.0), "Timing");
    let hint = match profile(cx).pace {
        SwapPace::Sent => "when the game has sent the loadout",
        SwapPace::Applied => "when the server has confirmed the loadout, slower",
        SwapPace::Fixed => "always after the click delay",
    };
    let mut row = wide_row(ui, cx, 0, "Next click", hint, true);
    row.control = Some(vec2(220.0, 28.0));
    row.segmented(
        &mut profile(cx).pace,
        &[
            ("Sent", SwapPace::Sent),
            ("Confirmed", SwapPace::Applied),
            ("Timer", SwapPace::Fixed),
        ],
    );
    let paced = paced(cx);
    let hint = "wait after the inventory key";
    wide_row(ui, cx, 1, "Inventory settle", hint, true).value(
        &mut profile(cx).menu_settle_ms,
        Unit::Millis,
        None,
    );
    let hint = "wait after the loadout menu keys, before the first click";
    wide_row(ui, cx, 2, "Loadout settle", hint, true).value(
        &mut profile(cx).loadout_settle_ms,
        Unit::Millis,
        None,
    );
    let hold = cx.state.swaps.profile != SwapProfileId::Skip;
    let hint = "uploads stay held this long after the sequence";
    wide_row(ui, cx, 3, "UL untick delay", hint, hold).value(
        &mut profile(cx).release_delay_ms,
        Unit::Millis,
        None,
    );
    let hint = "downloads stay held this much longer than uploads";
    wide_row(ui, cx, 4, "DL extra delay", hint, hold).value(
        &mut profile(cx).extra_delay_dl_ms,
        Unit::Millis,
        None,
    );
    let hint = "Destiny's own key, the same for all profiles";
    let mut row = wide_row(ui, cx, 5, "Inventory key", hint, true);
    bind_field(&mut row, cx, KeyTarget::Game(GameKey::Inventory), "");
    let mut row = wide_row(ui, cx, 6, "Loadout menu key", hint, true);
    bind_field(&mut row, cx, KeyTarget::Game(GameKey::Loadouts), "");
    let hint = "wait up to 60 ms for the slot's border to turn white";
    wide_row(ui, cx, 7, "Hover confirm", hint, true).toggle(&mut profile(cx).hover_confirm);
    let hint = if paced {
        TIMER_ONLY
    } else {
        "click again for up to 300 ms until the slot flashes white"
    };
    wide_row(ui, cx, 8, "Equip confirm", hint, !paced).toggle(&mut profile(cx).equip_confirm);
    wide_row(
        ui,
        cx,
        9,
        "Click length",
        "how long each click is held",
        true,
    )
    .value(&mut profile(cx).click_confirm_ms, Unit::Millis, None);
    let ending = profile(cx).ending_loadout > 0;
    let hint = if paced {
        "0 = none. Any other number clicks until the game has sent it"
    } else {
        "clicks on the ending loadout after the sequence"
    };
    wide_row(ui, cx, 10, "Ending clicks", hint, ending).value(
        &mut profile(cx).ending_clicks,
        Unit::None,
        None,
    );
    let hint = "how much the watch point's colour has to change, of 255";
    wide_row(ui, cx, 11, "Watch tolerance", hint, true).value(
        &mut profile(cx).watch_tolerance,
        Unit::None,
        None,
    );
    text(
        ui.painter(),
        cx.origin + vec2(92.0, 712.0),
        Align2::LEFT_CENTER,
        "Both confirms need the game to run at your monitor's resolution.",
        ui_font(11.0),
        HINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_found_is_told_as_columns_and_rows() {
        let slots = |columns: i32, count: i32| FoundSlots {
            version: FoundSlots::VERSION,
            width: 2560,
            height: 1440,
            points: (0..count)
                .map(|n| limiter_model::WindowPoint {
                    x: 100 + n % columns * 90,
                    y: 200 + n / columns * 90,
                })
                .collect(),
        };
        for (columns, count, expected) in [
            (4, 20, "20 slots, 4 columns x 5 rows, "),
            (2, 12, "12 slots, 2 columns x 6 rows, "),
            // The last row is not full.
            (4, 10, "10 slots, 4 columns x 3 rows, "),
            (4, 3, "3 slots, 3 columns x 1 row, "),
            (1, 5, "5 slots, 1 column x 5 rows, "),
            (1, 1, "1 slot, 1 column x 1 row, "),
        ] {
            let text = found_text(&slots(columns, count));
            assert_eq!(text, format!("{expected}in a window of 2560 x 1440"));
        }
    }

    #[test]
    fn order_accepts_any_separator_and_drops_bad_slots() {
        assert_eq!(parse_order("13, 14;17 0 21 300 13"), [13, 14, 17, 13]);
        assert!(parse_order("none").is_empty());
    }
}
