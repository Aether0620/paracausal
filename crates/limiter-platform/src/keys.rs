//! Keys and mouse buttons, with stable names for saving.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// A key or mouse button, as a Windows virtual-key code. Numpad Enter has the
/// same code as Enter, so it gets an extra bit.
///
/// Saved as its name, such as `"LControl"`, `"Numpad1"` or `"MouseX1"`. Keys
/// without a name in the table are saved by number, such as `"Vk0xE3"`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(u16);

/// Marks the numpad key of two with the same virtual-key code.
const NUMPAD: u16 = 0x100;

impl Key {
    /// Creates a key from a virtual-key code.
    pub const fn from_vk(vk: u16) -> Self {
        Self(vk)
    }

    /// The virtual-key code.
    pub const fn vk(self) -> u16 {
        self.0 & 0xFF
    }

    /// A number that is different for every key, for [`Self::from_code`]. The
    /// same as [`Self::vk`] for all keys but Numpad Enter.
    pub const fn code(self) -> u16 {
        self.0
    }

    /// The key with this [`Self::code`].
    pub const fn from_code(code: u16) -> Self {
        Self(code)
    }

    /// The key that Windows reports with these details. The numpad is told
    /// apart by position: without Num Lock, or with Shift, its keys have the
    /// virtual-key codes of the arrows and the keys around them.
    pub(crate) fn from_event(vk: u16, scan: u32, extended: bool) -> Self {
        match (scan, extended) {
            (0x47, false) => Self::Numpad7,
            (0x48, false) => Self::Numpad8,
            (0x49, false) => Self::Numpad9,
            (0x4B, false) => Self::Numpad4,
            (0x4C, false) => Self::Numpad5,
            (0x4D, false) => Self::Numpad6,
            (0x4F, false) => Self::Numpad1,
            (0x50, false) => Self::Numpad2,
            (0x51, false) => Self::Numpad3,
            (0x52, false) => Self::Numpad0,
            (0x53, false) => Self::Decimal,
            (0x1C, true) => Self::NumpadEnter,
            // The others have codes of their own.
            _ => Self(vk),
        }
    }

    /// Whether this is a numpad key that does something else without Num Lock.
    pub(crate) fn is_numpad_digit(self) -> bool {
        self.without_num_lock().is_some()
    }

    /// The virtual-key code of a numpad digit or point while Num Lock is off.
    pub(crate) fn without_num_lock(self) -> Option<u16> {
        let twin = match self {
            Self::Numpad0 => Self::Insert,
            Self::Numpad1 => Self::End,
            Self::Numpad2 => Self::Down,
            Self::Numpad3 => Self::PageDown,
            Self::Numpad4 => Self::Left,
            Self::Numpad5 => Self::Clear,
            Self::Numpad6 => Self::Right,
            Self::Numpad7 => Self::Home,
            Self::Numpad8 => Self::Up,
            Self::Numpad9 => Self::PageUp,
            Self::Decimal => Self::Delete,
            _ => return None,
        };
        Some(twin.0)
    }

    /// The name used in saved files.
    pub fn name(self) -> Cow<'static, str> {
        match KEY_NAMES.iter().find(|(vk, _)| *vk == self.0) {
            Some((_, name)) => Cow::Borrowed(name),
            None => Cow::Owned(format!("Vk0x{:02X}", self.0)),
        }
    }

    /// Reads a name, ignoring case.
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some((vk, _)) = KEY_NAMES.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)) {
            return Some(Self(*vk));
        }
        let vk = u16::from_str_radix(name.strip_prefix("Vk0x")?, 16).ok()?;
        (1..=0xFE).contains(&vk).then_some(Self(vk))
    }

    /// Whether `held` counts as this key. `Control`, `Shift` and `Menu` stand
    /// for both the left and the right key.
    pub(crate) fn covers(self, held: Self) -> bool {
        self == held
            || match self {
                Self::Control => [Self::LControl, Self::RControl].contains(&held),
                Self::Shift => [Self::LShift, Self::RShift].contains(&held),
                Self::Menu => [Self::LMenu, Self::RMenu].contains(&held),
                _ => false,
            }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let name = String::deserialize(de)?;
        Self::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown key {name:?}")))
    }
}

// Macro to define key constants and the name table.
macro_rules! keys {
    ($($name:ident = $vk:expr, $str:literal;)*) => {
        #[allow(non_upper_case_globals)] // Named like the saved names.
        impl Key {
            $(
                #[doc = concat!("Virtual key: ", $str)]
                pub const $name: Key = Key($vk);
            )*
        }

        const KEY_NAMES: &[(u16, &str)] = &[
            $(
                ($vk, $str),
            )*
        ];
    };
}

keys! {
    // Mouse buttons
    MouseLeft = VK_LBUTTON.0, "MouseLeft";
    MouseRight = VK_RBUTTON.0, "MouseRight";
    MouseMiddle = VK_MBUTTON.0, "MouseMiddle";
    MouseX1 = VK_XBUTTON1.0, "MouseX1";
    MouseX2 = VK_XBUTTON2.0, "MouseX2";

    // Special keys
    Cancel = VK_CANCEL.0, "Cancel";
    Back = VK_BACK.0, "Back";
    Tab = VK_TAB.0, "Tab";
    Clear = VK_CLEAR.0, "Clear";
    Return = VK_RETURN.0, "Return";
    Shift = VK_SHIFT.0, "Shift";
    Control = VK_CONTROL.0, "Control";
    Menu = VK_MENU.0, "Menu"; // Alt
    Pause = VK_PAUSE.0, "Pause";
    Capital = VK_CAPITAL.0, "Capital";
    Escape = VK_ESCAPE.0, "Escape";
    Space = VK_SPACE.0, "Space";
    PageUp = VK_PRIOR.0, "PageUp";
    PageDown = VK_NEXT.0, "PageDown";
    End = VK_END.0, "End";
    Home = VK_HOME.0, "Home";
    Left = VK_LEFT.0, "Left";
    Up = VK_UP.0, "Up";
    Right = VK_RIGHT.0, "Right";
    Down = VK_DOWN.0, "Down";
    Select = VK_SELECT.0, "Select";
    Print = VK_PRINT.0, "Print";
    Execute = VK_EXECUTE.0, "Execute";
    Snapshot = VK_SNAPSHOT.0, "Snapshot";
    Insert = VK_INSERT.0, "Insert";
    Delete = VK_DELETE.0, "Delete";
    Help = VK_HELP.0, "Help";

    // Digits
    Key0 = VK_0.0, "Key0";
    Key1 = VK_1.0, "Key1";
    Key2 = VK_2.0, "Key2";
    Key3 = VK_3.0, "Key3";
    Key4 = VK_4.0, "Key4";
    Key5 = VK_5.0, "Key5";
    Key6 = VK_6.0, "Key6";
    Key7 = VK_7.0, "Key7";
    Key8 = VK_8.0, "Key8";
    Key9 = VK_9.0, "Key9";

    // Letters
    A = 0x41, "A";
    B = 0x42, "B";
    C = 0x43, "C";
    D = 0x44, "D";
    E = 0x45, "E";
    F = 0x46, "F";
    G = 0x47, "G";
    H = 0x48, "H";
    I = 0x49, "I";
    J = 0x4A, "J";
    K = 0x4B, "K";
    L = 0x4C, "L";
    M = 0x4D, "M";
    N = 0x4E, "N";
    O = 0x4F, "O";
    P = 0x50, "P";
    Q = 0x51, "Q";
    R = 0x52, "R";
    S = 0x53, "S";
    T = 0x54, "T";
    U = 0x55, "U";
    V = 0x56, "V";
    W = 0x57, "W";
    X = 0x58, "X";
    Y = 0x59, "Y";
    Z = 0x5A, "Z";

    // Windows keys
    LWin = VK_LWIN.0, "LWin";
    RWin = VK_RWIN.0, "RWin";
    Apps = VK_APPS.0, "Apps";
    Sleep = VK_SLEEP.0, "Sleep";

    // Numpad
    Numpad0 = VK_NUMPAD0.0, "Numpad0";
    Numpad1 = VK_NUMPAD1.0, "Numpad1";
    Numpad2 = VK_NUMPAD2.0, "Numpad2";
    Numpad3 = VK_NUMPAD3.0, "Numpad3";
    Numpad4 = VK_NUMPAD4.0, "Numpad4";
    Numpad5 = VK_NUMPAD5.0, "Numpad5";
    Numpad6 = VK_NUMPAD6.0, "Numpad6";
    Numpad7 = VK_NUMPAD7.0, "Numpad7";
    Numpad8 = VK_NUMPAD8.0, "Numpad8";
    Numpad9 = VK_NUMPAD9.0, "Numpad9";
    Multiply = VK_MULTIPLY.0, "Multiply";
    Add = VK_ADD.0, "Add";
    Separator = VK_SEPARATOR.0, "Separator";
    Subtract = VK_SUBTRACT.0, "Subtract";
    Decimal = VK_DECIMAL.0, "Decimal";
    Divide = VK_DIVIDE.0, "Divide";
    NumpadEnter = VK_RETURN.0 | NUMPAD, "NumpadEnter";

    // Function keys
    F1 = VK_F1.0, "F1";
    F2 = VK_F2.0, "F2";
    F3 = VK_F3.0, "F3";
    F4 = VK_F4.0, "F4";
    F5 = VK_F5.0, "F5";
    F6 = VK_F6.0, "F6";
    F7 = VK_F7.0, "F7";
    F8 = VK_F8.0, "F8";
    F9 = VK_F9.0, "F9";
    F10 = VK_F10.0, "F10";
    F11 = VK_F11.0, "F11";
    F12 = VK_F12.0, "F12";
    F13 = VK_F13.0, "F13";
    F14 = VK_F14.0, "F14";
    F15 = VK_F15.0, "F15";
    F16 = VK_F16.0, "F16";
    F17 = VK_F17.0, "F17";
    F18 = VK_F18.0, "F18";
    F19 = VK_F19.0, "F19";
    F20 = VK_F20.0, "F20";
    F21 = VK_F21.0, "F21";
    F22 = VK_F22.0, "F22";
    F23 = VK_F23.0, "F23";
    F24 = VK_F24.0, "F24";

    // Lock keys
    NumLock = VK_NUMLOCK.0, "NumLock";
    Scroll = VK_SCROLL.0, "Scroll";

    // Left/Right modifiers
    LShift = VK_LSHIFT.0, "LShift";
    RShift = VK_RSHIFT.0, "RShift";
    LControl = VK_LCONTROL.0, "LControl";
    RControl = VK_RCONTROL.0, "RControl";
    LMenu = VK_LMENU.0, "LMenu";
    RMenu = VK_RMENU.0, "RMenu";

    // Media keys
    VolumeMute = VK_VOLUME_MUTE.0, "VolumeMute";
    VolumeDown = VK_VOLUME_DOWN.0, "VolumeDown";
    VolumeUp = VK_VOLUME_UP.0, "VolumeUp";
    MediaNextTrack = VK_MEDIA_NEXT_TRACK.0, "MediaNextTrack";
    MediaPrevTrack = VK_MEDIA_PREV_TRACK.0, "MediaPrevTrack";
    MediaStop = VK_MEDIA_STOP.0, "MediaStop";
    MediaPlayPause = VK_MEDIA_PLAY_PAUSE.0, "MediaPlayPause";

    // OEM keys (US keyboard)
    Semicolon = VK_OEM_1.0, "Semicolon";
    Plus = VK_OEM_PLUS.0, "Plus";
    Comma = VK_OEM_COMMA.0, "Comma";
    Minus = VK_OEM_MINUS.0, "Minus";
    Period = VK_OEM_PERIOD.0, "Period";
    Slash = VK_OEM_2.0, "Slash";
    Tilde = VK_OEM_3.0, "Tilde";
    BracketLeft = VK_OEM_4.0, "BracketLeft";
    Backslash = VK_OEM_5.0, "Backslash";
    BracketRight = VK_OEM_6.0, "BracketRight";
    Quote = VK_OEM_7.0, "Quote";
    Oem8 = 0xDF, "Oem8";
    Oem102 = VK_OEM_102.0, "Oem102";
    ProcessKey = VK_PROCESSKEY.0, "ProcessKey";
    Packet = VK_PACKET.0, "Packet";
    Play = 0xFA, "Play";
    Zoom = 0xFB, "Zoom";
    OemClear = 0xFE, "OemClear";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_read_back() {
        for vk in 1..=0xFE {
            let key = Key::from_vk(vk);
            assert_eq!(Key::from_name(&key.name()), Some(key));
        }
        let mut names: Vec<_> = KEY_NAMES.iter().map(|(_, n)| n.to_lowercase()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), KEY_NAMES.len());
        let enter = Key::NumpadEnter;
        assert_eq!(Key::from_name("NumpadEnter"), Some(enter));
        assert_eq!(Key::from_code(enter.code()), enter);
        assert_eq!(enter.vk(), Key::Return.vk());
        assert_ne!(enter, Key::Return);
        assert_eq!(Key::from_name("lcontrol"), Some(Key::LControl));
        assert_eq!(Key::from_name("nonsense"), None);
        assert_eq!(Key::from_name("Vk0xFFFF"), None);
    }

    #[test]
    fn the_numpad_is_told_apart_by_position() {
        // Scan code, code with and without Num Lock, and the numpad key.
        let twins = [
            (0x52, 0x60, 0x2D, Key::Numpad0, Key::Insert),
            (0x4F, 0x61, 0x23, Key::Numpad1, Key::End),
            (0x50, 0x62, 0x28, Key::Numpad2, Key::Down),
            (0x51, 0x63, 0x22, Key::Numpad3, Key::PageDown),
            (0x4B, 0x64, 0x25, Key::Numpad4, Key::Left),
            (0x4C, 0x65, 0x0C, Key::Numpad5, Key::Clear),
            (0x4D, 0x66, 0x27, Key::Numpad6, Key::Right),
            (0x47, 0x67, 0x24, Key::Numpad7, Key::Home),
            (0x48, 0x68, 0x26, Key::Numpad8, Key::Up),
            (0x49, 0x69, 0x21, Key::Numpad9, Key::PageUp),
            (0x53, 0x6E, 0x2E, Key::Decimal, Key::Delete),
        ];
        for (scan, on, off, numpad, twin) in twins {
            assert_eq!(Key::from_event(on, scan, false), numpad);
            assert_eq!(Key::from_event(off, scan, false), numpad);
            assert_eq!(numpad.without_num_lock(), Some(off));
            // The separate key sends the same scan code, marked as extended.
            assert_eq!(Key::from_event(off, scan, true), twin);
        }
        assert_eq!(Key::from_event(0x0D, 0x1C, false), Key::Return);
        assert_eq!(Key::from_event(0x0D, 0x1C, true), Key::NumpadEnter);
        // Numpad / * - + next to / (or -), Print Screen, - and =.
        for (vk, scan, extended, key) in [
            (0x6F, 0x35, true, Key::Divide),
            (0xBF, 0x35, false, Key::Slash),
            (0x6A, 0x37, false, Key::Multiply),
            (0x2C, 0x37, true, Key::Snapshot),
            (0x6D, 0x4A, false, Key::Subtract),
            (0xBD, 0x0C, false, Key::Minus),
            (0x6B, 0x4E, false, Key::Add),
            (0xBB, 0x0D, false, Key::Plus),
        ] {
            assert_eq!(Key::from_event(vk, scan, extended), key);
        }
        // Programs may leave the scan code out.
        assert_eq!(Key::from_event(0x64, 0, false), Key::Numpad4);
        assert_eq!(Key::from_event(0x25, 0, false), Key::Left);
    }

    #[test]
    fn no_two_keys_look_the_same() {
        // These stand for either side and are never captured.
        let generic = [Key::Shift, Key::Control, Key::Menu];
        let mut labels = std::collections::BTreeMap::new();
        for (code, name) in KEY_NAMES {
            if generic.contains(&Key(*code)) {
                continue;
            }
            let other = labels.insert(limiter_model::key_label(name), name);
            assert_eq!(other, None, "looks like {name}");
        }
        assert_eq!(limiter_model::key_label("Numpad4"), "Num 4");
        assert_eq!(limiter_model::key_label("Left"), "Left");
        assert_eq!(limiter_model::key_label("NumpadEnter"), "Num Enter");
        assert_eq!(limiter_model::key_label("Return"), "Enter");
    }

    #[test]
    fn saved_as_a_name() {
        let json = serde_json::to_string(&Key::LControl).unwrap();
        assert_eq!(json, "\"LControl\"");
        let key: Key = serde_json::from_str("\"MouseX1\"").unwrap();
        assert_eq!(key, Key::MouseX1);
        assert!(serde_json::from_str::<Key>("\"nonsense\"").is_err());
    }
}
