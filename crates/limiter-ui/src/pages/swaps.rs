//! Loadout swap profiles. This page has its own fixed layout.

use eframe::egui::{pos2, vec2, Align2, Color32, Rect, Ui};
use limiter_model::{
    GameKey, KeyTarget, PixelPoint, PixelTarget, SwapEnd, SwapOrder, SwapProfile, SwapProfileId,
    UiCommand, DEFAULT_POINT_COUNT, SLOT_COUNT,
};

use super::{bind_field, Capture, Cx};
use crate::theme::*;
use crate::widgets::{
    accent_button_at, button_at, click_area, fixed_card, fixed_row, header, segmented_at, text,
    Row, Unit, CARD_RADIUS,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Sequence,
    Ports,
    Timing,
    QuickSwap,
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
    let tabs = cx.at(78.0, 140.0, 440.0, 28.0);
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
    }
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
}

/// Rows on a 32-point pitch inside one of the two upper cards.
fn compact_row<'u>(ui: &'u mut Ui, cx: &Cx<'_>, x: f32, index: usize, label: &str) -> Row<'u> {
    let rect = cx.at(x, 212.0 + 32.0 * index as f32, 316.0, 32.0);
    let mut row = fixed_row(ui, cx.accent, rect, false, label, "", true);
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
    compact_row(ui, cx, x, 3, "Click delay").value(
        &mut profile(cx).click_delay_ms,
        Unit::Millis,
        None,
    );
    compact_row(ui, cx, x, 4, "Advanced delay").toggle(&mut profile(cx).advanced_delay);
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
        "Click a loadout to switch its bind on. Click points come from profile 1's slots.",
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

/// Whether a loadout has nowhere to click: not captured, and no default.
fn is_unset(index: usize, point: Option<PixelPoint>) -> bool {
    point.is_none() && index >= DEFAULT_POINT_COUNT
}

fn loadouts(ui: &Ui, cx: &mut Cx<'_>) {
    let id = cx.state.swaps.profile;
    let card = cx.at(78.0, 456.0, 644.0, 300.0);
    let painter = ui.painter();
    painter.rect_filled(card, CARD_RADIUS, CARD);
    header(painter, card.min + vec2(14.0, 19.5), "Loadouts", HINT);
    let all = Capture::Pixel(PixelTarget::AllSlots { profile: id });
    let capturing_all = cx.state.capture == Some(all);
    let (note, button) = if capturing_all {
        (
            "Press Shift+0 in game, then click slots 1 to 20",
            "Stop editing",
        )
    } else {
        ("Capture all loadout pixels", "Start editing")
    };
    text(
        painter,
        card.min + vec2(110.0, 21.5),
        Align2::LEFT_CENTER,
        note,
        ui_font(11.5),
        if capturing_all { cx.accent.main } else { HINT },
    );
    let start = cx.at(576.0, 463.0, 132.0, 28.0);
    if button_at(ui, ui.scope_id().with("all slots"), start, button, true).clicked() {
        cx.toggle_capture(all);
    }

    for index in 0..SLOT_COUNT {
        let (column, row) = ((index % 4) as f32, (index / 4) as f32);
        let rect = cx.at(90.0 + 155.0 * column, 502.0 + 42.0 * row, 145.0, 36.0);
        let edit = Rect::from_center_size(rect.right_center() - vec2(31.0, 0.0), vec2(46.0, 24.0));
        // The Edit button is added later, so it wins clicks over the slot.
        let slot_response = click_area(ui, ui.scope_id().with(("slot", index)), rect, true);
        let slot = &mut profile(cx).slots[index];
        if slot_response.clicked() {
            slot.enabled = !slot.enabled;
        }
        let on = slot.enabled;
        let point = slot.point;
        let (fill, dot, number, font) = if on {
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
        let capture = Capture::Pixel(PixelTarget::Slot {
            profile: id,
            slot: index as u8,
        });
        let label = if cx.state.capture == Some(capture) {
            "F2..."
        } else {
            "Edit"
        };
        let response = button_at(ui, ui.scope_id().with(("edit", index)), edit, label, true);
        let tip = if point.is_none() && !is_unset(index, point) {
            "Uses the default point for your resolution".to_owned()
        } else {
            point_text(point)
        };
        if response.on_hover_text(tip).clicked() {
            cx.toggle_capture(capture);
        }
        if is_unset(index, point) {
            // This slot is used but has nowhere to click.
            let mark = pos2(edit.left() - 9.0, rect.center().y);
            painter.circle_filled(mark, 2.5, if on { WARNING } else { DOT_OFF });
        }
    }
    let missing = profile(cx)
        .slots
        .iter()
        .enumerate()
        .any(|(index, s)| s.enabled && is_unset(index, s.point));
    let (note, color): (_, Color32) = if missing {
        (
            "Slots with a red dot have no click point yet. Use Edit: hover the slot in game, press F2.",
            WARNING,
        )
    } else {
        (
            "Click a slot to include it. 1 to 12 have default click points, 13 to 20 need Edit (hover, then F2).",
            HINT,
        )
    };
    text(
        painter,
        card.min + vec2(14.0, 268.0),
        Align2::LEFT_CENTER,
        note,
        ui_font(11.0),
        color,
    );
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
    fixed_card(ui, cx.at(78.0, 176.0, 644.0, 560.0), "Timing");
    let hint = "wait after the inventory key";
    wide_row(ui, cx, 0, "Inventory settle", hint, true).value(
        &mut profile(cx).menu_settle_ms,
        Unit::Millis,
        None,
    );
    let hint = "wait after the loadout menu keys, before the first click";
    wide_row(ui, cx, 1, "Loadout settle", hint, true).value(
        &mut profile(cx).loadout_settle_ms,
        Unit::Millis,
        None,
    );
    let hold = cx.state.swaps.profile != SwapProfileId::Skip;
    let hint = "uploads stay held this long after the sequence";
    wide_row(ui, cx, 2, "UL untick delay", hint, hold).value(
        &mut profile(cx).release_delay_ms,
        Unit::Millis,
        None,
    );
    let hint = "downloads stay held this much longer than uploads";
    wide_row(ui, cx, 3, "DL extra delay", hint, hold).value(
        &mut profile(cx).extra_delay_dl_ms,
        Unit::Millis,
        None,
    );
    let hint = "Destiny's own key, the same for all profiles";
    let mut row = wide_row(ui, cx, 4, "Inventory key", hint, true);
    bind_field(&mut row, cx, KeyTarget::Game(GameKey::Inventory), "");
    let mut row = wide_row(ui, cx, 5, "Loadout menu key", hint, true);
    bind_field(&mut row, cx, KeyTarget::Game(GameKey::Loadouts), "");
    let hint = "wait up to 60 ms for the slot's border to turn white";
    wide_row(ui, cx, 6, "Hover confirm", hint, true).toggle(&mut profile(cx).hover_confirm);
    let hint = "click again for up to 300 ms until the slot flashes white";
    wide_row(ui, cx, 7, "Equip confirm", hint, true).toggle(&mut profile(cx).equip_confirm);
    wide_row(
        ui,
        cx,
        8,
        "Click length",
        "how long each click is held",
        true,
    )
    .value(&mut profile(cx).click_confirm_ms, Unit::Millis, None);
    let ending = profile(cx).ending_loadout > 0;
    let hint = "clicks on the ending loadout after the sequence";
    wide_row(ui, cx, 9, "Ending clicks", hint, ending).value(
        &mut profile(cx).ending_clicks,
        Unit::None,
        None,
    );
    let hint = "how much the watch point's colour has to change, of 255";
    wide_row(ui, cx, 10, "Watch tolerance", hint, true).value(
        &mut profile(cx).watch_tolerance,
        Unit::None,
        None,
    );
    let sent = profile(cx).end_on == SwapEnd::Sent;
    let hint = "7500 packet that counts as a sent loadout";
    wide_row(ui, cx, 11, "Sent size", hint, sent).value(
        &mut profile(cx).sent_size,
        Unit::None,
        Some("any"),
    );
    let sized = sent && profile(cx).sent_size > 0;
    wide_row(ui, cx, 12, "Sent tolerance", "+/- bytes around it", sized).value(
        &mut profile(cx).sent_tolerance,
        Unit::None,
        Some("exact"),
    );
    text(
        ui.painter(),
        cx.origin + vec2(92.0, 750.0),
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
    fn order_accepts_any_separator_and_drops_bad_slots() {
        assert_eq!(parse_order("13, 14;17 0 21 300 13"), [13, 14, 17, 13]);
        assert!(parse_order("none").is_empty());
    }
}
