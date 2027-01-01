//! Layouts of the inputs overlay, as data.
//!
//! Positions and sizes are in units: one unit is an ordinary key and the gap
//! to the next one. Keys are named as `limiter-platform` names them.

use crate::InputLayout;

/// One key or mouse button of a layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputKey {
    /// Platform key name.
    pub key: &'static str,
    /// Shown unless the user has set another.
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A place in a layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputArea {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The mouse of a layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputMouse {
    pub buttons: [InputKey; 5],
    /// Shows which way the wheel turned.
    pub wheel: InputArea,
    /// Shows the movement.
    pub pad: InputArea,
}

/// The places of one [`InputLayout`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputsLayout {
    pub keys: &'static [InputKey],
    pub mouse: Option<InputMouse>,
}

const fn k(
    key: &'static str,
    label: &'static str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> InputKey {
    InputKey {
        key,
        label,
        x,
        y,
        width,
        height,
    }
}

const fn area(x: f32, y: f32, width: f32, height: f32) -> InputArea {
    InputArea {
        x,
        y,
        width,
        height,
    }
}

/// The mouse with its left edge and top here. It is 4 units wide and high.
const fn mouse(x: f32, y: f32) -> InputMouse {
    InputMouse {
        buttons: [
            k("MouseLeft", "M1", x, y, 1.5, 1.5),
            k("MouseMiddle", "M3", x + 1.5, y, 1.0, 1.0),
            k("MouseRight", "M2", x + 2.5, y, 1.5, 1.5),
            k("MouseX2", "M5", x, y + 1.5, 1.0, 1.25),
            k("MouseX1", "M4", x, y + 2.75, 1.0, 1.25),
        ],
        wheel: area(x + 1.5, y + 1.0, 1.0, 0.5),
        pad: area(x + 1.0, y + 1.5, 3.0, 2.5),
    }
}

const DESTINY: InputsLayout = InputsLayout {
    keys: &[
        k("Key1", "1", 1.5, 0.0, 1.0, 1.0),
        k("Key2", "2", 2.5, 0.0, 1.0, 1.0),
        k("Key3", "3", 3.5, 0.0, 1.0, 1.0),
        k("Tab", "Tab", 0.0, 1.0, 1.5, 1.0),
        k("Q", "Q", 1.5, 1.0, 1.0, 1.0),
        k("W", "W", 2.5, 1.0, 1.0, 1.0),
        k("E", "E", 3.5, 1.0, 1.0, 1.0),
        k("R", "R", 4.5, 1.0, 1.0, 1.0),
        k("LShift", "Shift", 0.0, 2.0, 1.75, 1.0),
        k("A", "A", 1.75, 2.0, 1.0, 1.0),
        k("S", "S", 2.75, 2.0, 1.0, 1.0),
        k("D", "D", 3.75, 2.0, 1.0, 1.0),
        k("F", "F", 4.75, 2.0, 1.0, 1.0),
        k("LControl", "Ctrl", 0.0, 3.0, 2.0, 1.0),
        k("X", "X", 2.25, 3.0, 1.0, 1.0),
        k("C", "C", 3.25, 3.0, 1.0, 1.0),
        k("V", "V", 4.25, 3.0, 1.0, 1.0),
        k("Space", "Space", 1.75, 4.0, 4.0, 1.0),
    ],
    mouse: Some(mouse(6.25, 0.5)),
};

const WASD: InputsLayout = InputsLayout {
    keys: &[
        k("W", "W", 1.5, 0.5, 1.0, 1.0),
        k("A", "A", 0.5, 1.5, 1.0, 1.0),
        k("S", "S", 1.5, 1.5, 1.0, 1.0),
        k("D", "D", 2.5, 1.5, 1.0, 1.0),
        k("LShift", "Shift", 0.0, 2.5, 1.5, 1.0),
        k("Space", "Space", 1.5, 2.5, 2.5, 1.0),
    ],
    mouse: Some(mouse(4.5, 0.0)),
};

const MOUSE: InputsLayout = InputsLayout {
    keys: &[],
    mouse: Some(mouse(0.0, 0.0)),
};

/// A keyboard without its number pad.
const FULL: InputsLayout = InputsLayout {
    keys: &[
        k("Escape", "Esc", 0.0, 0.0, 1.0, 1.0),
        k("F1", "F1", 1.5, 0.0, 1.0, 1.0),
        k("F2", "F2", 2.5, 0.0, 1.0, 1.0),
        k("F3", "F3", 3.5, 0.0, 1.0, 1.0),
        k("F4", "F4", 4.5, 0.0, 1.0, 1.0),
        k("F5", "F5", 6.0, 0.0, 1.0, 1.0),
        k("F6", "F6", 7.0, 0.0, 1.0, 1.0),
        k("F7", "F7", 8.0, 0.0, 1.0, 1.0),
        k("F8", "F8", 9.0, 0.0, 1.0, 1.0),
        k("F9", "F9", 10.5, 0.0, 1.0, 1.0),
        k("F10", "F10", 11.5, 0.0, 1.0, 1.0),
        k("F11", "F11", 12.5, 0.0, 1.0, 1.0),
        k("F12", "F12", 13.5, 0.0, 1.0, 1.0),
        k("Tilde", "`", 0.0, 1.25, 1.0, 1.0),
        k("Key1", "1", 1.0, 1.25, 1.0, 1.0),
        k("Key2", "2", 2.0, 1.25, 1.0, 1.0),
        k("Key3", "3", 3.0, 1.25, 1.0, 1.0),
        k("Key4", "4", 4.0, 1.25, 1.0, 1.0),
        k("Key5", "5", 5.0, 1.25, 1.0, 1.0),
        k("Key6", "6", 6.0, 1.25, 1.0, 1.0),
        k("Key7", "7", 7.0, 1.25, 1.0, 1.0),
        k("Key8", "8", 8.0, 1.25, 1.0, 1.0),
        k("Key9", "9", 9.0, 1.25, 1.0, 1.0),
        k("Key0", "0", 10.0, 1.25, 1.0, 1.0),
        k("Minus", "-", 11.0, 1.25, 1.0, 1.0),
        k("Plus", "=", 12.0, 1.25, 1.0, 1.0),
        k("Back", "Back", 13.0, 1.25, 1.5, 1.0),
        k("Tab", "Tab", 0.0, 2.25, 1.5, 1.0),
        k("Q", "Q", 1.5, 2.25, 1.0, 1.0),
        k("W", "W", 2.5, 2.25, 1.0, 1.0),
        k("E", "E", 3.5, 2.25, 1.0, 1.0),
        k("R", "R", 4.5, 2.25, 1.0, 1.0),
        k("T", "T", 5.5, 2.25, 1.0, 1.0),
        k("Y", "Y", 6.5, 2.25, 1.0, 1.0),
        k("U", "U", 7.5, 2.25, 1.0, 1.0),
        k("I", "I", 8.5, 2.25, 1.0, 1.0),
        k("O", "O", 9.5, 2.25, 1.0, 1.0),
        k("P", "P", 10.5, 2.25, 1.0, 1.0),
        k("BracketLeft", "[", 11.5, 2.25, 1.0, 1.0),
        k("BracketRight", "]", 12.5, 2.25, 1.0, 1.0),
        k("Backslash", "\\", 13.5, 2.25, 1.0, 1.0),
        k("Capital", "Caps", 0.0, 3.25, 1.75, 1.0),
        k("A", "A", 1.75, 3.25, 1.0, 1.0),
        k("S", "S", 2.75, 3.25, 1.0, 1.0),
        k("D", "D", 3.75, 3.25, 1.0, 1.0),
        k("F", "F", 4.75, 3.25, 1.0, 1.0),
        k("G", "G", 5.75, 3.25, 1.0, 1.0),
        k("H", "H", 6.75, 3.25, 1.0, 1.0),
        k("J", "J", 7.75, 3.25, 1.0, 1.0),
        k("K", "K", 8.75, 3.25, 1.0, 1.0),
        k("L", "L", 9.75, 3.25, 1.0, 1.0),
        k("Semicolon", ";", 10.75, 3.25, 1.0, 1.0),
        k("Quote", "'", 11.75, 3.25, 1.0, 1.0),
        k("Return", "Enter", 12.75, 3.25, 1.75, 1.0),
        k("LShift", "Shift", 0.0, 4.25, 2.25, 1.0),
        k("Z", "Z", 2.25, 4.25, 1.0, 1.0),
        k("X", "X", 3.25, 4.25, 1.0, 1.0),
        k("C", "C", 4.25, 4.25, 1.0, 1.0),
        k("V", "V", 5.25, 4.25, 1.0, 1.0),
        k("B", "B", 6.25, 4.25, 1.0, 1.0),
        k("N", "N", 7.25, 4.25, 1.0, 1.0),
        k("M", "M", 8.25, 4.25, 1.0, 1.0),
        k("Comma", ",", 9.25, 4.25, 1.0, 1.0),
        k("Period", ".", 10.25, 4.25, 1.0, 1.0),
        k("Slash", "/", 11.25, 4.25, 1.0, 1.0),
        k("RShift", "Shift", 12.25, 4.25, 2.25, 1.0),
        k("LControl", "Ctrl", 0.0, 5.25, 1.5, 1.0),
        k("LWin", "Win", 1.5, 5.25, 1.25, 1.0),
        k("LMenu", "Alt", 2.75, 5.25, 1.25, 1.0),
        k("Space", "Space", 4.0, 5.25, 6.0, 1.0),
        k("RMenu", "Alt", 10.0, 5.25, 1.5, 1.0),
        k("Apps", "Menu", 11.5, 5.25, 1.5, 1.0),
        k("RControl", "Ctrl", 13.0, 5.25, 1.5, 1.0),
        k("Up", "Up", 15.75, 4.25, 1.0, 1.0),
        k("Left", "Lt", 14.75, 5.25, 1.0, 1.0),
        k("Down", "Dn", 15.75, 5.25, 1.0, 1.0),
        k("Right", "Rt", 16.75, 5.25, 1.0, 1.0),
    ],
    mouse: Some(mouse(18.25, 1.25)),
};

impl InputLayout {
    /// `None` for the pressed keys, which have no fixed places.
    pub fn data(self) -> Option<&'static InputsLayout> {
        match self {
            Self::Keys => None,
            Self::Destiny => Some(&DESTINY),
            Self::WasdMouse => Some(&WASD),
            Self::Mouse => Some(&MOUSE),
            Self::Full => Some(&FULL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn areas(layout: &InputsLayout) -> Vec<(&'static str, InputArea)> {
        let of = |k: &InputKey| (k.key, area(k.x, k.y, k.width, k.height));
        let mut out: Vec<_> = layout.keys.iter().map(of).collect();
        if let Some(mouse) = &layout.mouse {
            out.extend(mouse.buttons.iter().map(of));
            out.extend([("wheel", mouse.wheel), ("pad", mouse.pad)]);
        }
        out
    }

    fn layouts() -> impl Iterator<Item = &'static InputsLayout> {
        InputLayout::ALL.into_iter().filter_map(InputLayout::data)
    }

    #[test]
    fn nothing_overlaps_or_is_left_of_or_above_the_origin() {
        assert_eq!(layouts().count(), 4);
        for layout in layouts() {
            let areas = areas(layout);
            for (i, (name, a)) in areas.iter().enumerate() {
                assert!(a.x >= 0.0 && a.y >= 0.0, "{name}");
                assert!(a.width >= 0.5 && a.height >= 0.5, "{name}");
                for (other, b) in &areas[i + 1..] {
                    let apart = a.x + a.width <= b.x
                        || b.x + b.width <= a.x
                        || a.y + a.height <= b.y
                        || b.y + b.height <= a.y;
                    assert!(apart, "{name} and {other}");
                }
            }
        }
    }

    /// The names are read from the table of `limiter-platform`, which this
    /// crate must not depend on.
    #[test]
    fn every_key_is_one_the_platform_knows() {
        let table = include_str!("../../limiter-platform/src/keys.rs").replace('\r', "");
        let table = table.split_once("keys! {\n    // Mouse").expect("table").1;
        let table = table.split("#[cfg(test)]").next().unwrap_or_default();
        let known: Vec<&str> = table
            .lines()
            .filter_map(|line| line.trim().split_once(" = ")?.1.split('"').nth(1))
            .collect();
        assert!(known.len() > 140, "{}", known.len());
        for layout in layouts() {
            let mouse = layout.mouse.iter().flat_map(|m| &m.buttons);
            for key in layout.keys.iter().chain(mouse) {
                assert!(known.contains(&key.key), "{}", key.key);
                assert!(!key.label.is_empty());
            }
        }
    }
}
