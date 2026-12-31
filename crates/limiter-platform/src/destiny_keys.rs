//! Reads which keys Destiny uses, from its settings file `cvars.xml`.
//!
//! The file is only ever read. It lists two keys per action, such as
//! `<cvar name="jump" value="space!mouse wheel up" />`, with `unused` for none.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::keys::Key;

/// Far more than Destiny writes.
const MAX_SIZE: u64 = 1024 * 1024;

/// Why Destiny's keys are not known.
#[derive(Debug, Error)]
pub enum KeysError {
    /// Destiny has not saved any settings for this Windows user.
    #[error("Destiny's settings file was not found")]
    Missing,
    /// The file could not be read.
    #[error("Destiny's settings file could not be read: {0}")]
    Unreadable(io::Error),
    /// The file has no complete list of keys.
    #[error("Destiny's settings file is damaged")]
    Damaged,
}

/// What an action is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    /// A key or mouse button. The first one that can be pressed.
    Key(Key),
    /// Only to something that cannot be pressed here, such as the mouse wheel.
    /// With Destiny's name for it.
    Unusable(String),
}

/// All bindings in the file, by Destiny's name for the action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DestinyKeys(BTreeMap<String, Bound>);

impl DestinyKeys {
    /// What an action such as `move_forward` is bound to. `None` if it is not
    /// bound, or not in the file.
    pub fn get(&self, action: &str) -> Option<&Bound> {
        self.0.get(action)
    }
}

/// Where Destiny keeps the file for this Windows user.
pub fn default_path() -> Option<PathBuf> {
    let settings = crate::config::default_path("Bungie", "DestinyPC")?;
    Some(settings.join("prefs").join("cvars.xml"))
}

/// Reads the file. Never changes it.
pub fn read(path: &Path) -> Result<DestinyKeys, KeysError> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_SIZE).read_to_end(&mut bytes))
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => KeysError::Missing,
            _ => KeysError::Unreadable(error),
        })?;
    parse(&String::from_utf8_lossy(&bytes)).ok_or(KeysError::Damaged)
}

/// `None` if the list of keys is missing, empty or cut off.
fn parse(text: &str) -> Option<DestinyKeys> {
    let mut keys = BTreeMap::new();
    let mut inside = false;
    let mut listed = false;
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        // Destiny writes no comments and no `>` in values.
        let end = rest.find('>')?;
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if tag.starts_with("namespace") {
            inside = attribute(tag, "name").as_deref() == Some("key bindings");
        } else if tag.starts_with("/namespace") && inside {
            return listed.then_some(DestinyKeys(keys));
        } else if inside && tag.starts_with("cvar") {
            let (Some(name), Some(value)) = (attribute(tag, "name"), attribute(tag, "value"))
            else {
                continue;
            };
            listed = true;
            if let Some(bound) = bound(&value) {
                keys.insert(name, bound);
            }
        }
    }
    None
}

/// The value of ` name="value"` in a tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let value = &tag[start..];
    let value = &value[..value.find('"')?];
    let entities = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        // Last, so that nothing is replaced twice.
        ("&amp;", "&"),
    ];
    let plain = |text: String, (entity, plain): (&str, &str)| text.replace(entity, plain);
    Some(entities.into_iter().fold(value.to_owned(), plain))
}

/// `None` if nothing is bound.
fn bound(value: &str) -> Option<Bound> {
    // The key `!` itself is Shift and 1, so it cannot be in here.
    let names = || {
        let names = value.split('!').map(str::trim);
        names.filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("unused"))
    };
    names()
        .find_map(key)
        .map(Bound::Key)
        .or_else(|| Some(Bound::Unusable(names().next()?.to_owned())))
}

/// The key for Destiny's name. `None` for the mouse wheel, for several keys at
/// once, and for names that are not known here.
fn key(name: &str) -> Option<Key> {
    let name = name.to_ascii_lowercase();
    if let Some(key) = NAMES.iter().find(|(known, _)| *known == name) {
        return Some(key.1);
    }
    let mut letters = name.chars();
    if let (Some(letter), None) = (letters.next(), letters.next()) {
        return match letter {
            'a'..='z' => Key::from_name(&name),
            '0'..='9' => Key::from_name(&format!("Key{letter}")),
            _ => None,
        };
    }
    if let Some(key) = name.strip_prefix("keypad ") {
        return match key {
            "+" | "plus" => Some(Key::Add),
            "-" | "minus" => Some(Key::Subtract),
            "*" => Some(Key::Multiply),
            "/" => Some(Key::Divide),
            "." => Some(Key::Decimal),
            "enter" | "return" => Some(Key::NumpadEnter),
            digit => Key::from_name(&format!("Numpad{digit}")).filter(|_| digit.len() == 1),
        };
    }
    let number: u8 = name.strip_prefix('f')?.parse().ok()?;
    Key::from_name(&format!("F{number}"))
}

/// Seen in settings files, or the obvious name.
const NAMES: &[(&str, Key)] = &[
    ("left mouse button", Key::MouseLeft),
    ("right mouse button", Key::MouseRight),
    ("middle mouse button", Key::MouseMiddle),
    ("extra mouse button 1", Key::MouseX1),
    ("extra mouse button 2", Key::MouseX2),
    ("space", Key::Space),
    ("spacebar", Key::Space),
    ("tab", Key::Tab),
    ("return", Key::Return),
    ("enter", Key::Return),
    ("escape", Key::Escape),
    ("backspace", Key::Back),
    ("caps lock", Key::Capital),
    ("shift", Key::LShift),
    ("left shift", Key::LShift),
    ("right shift", Key::RShift),
    ("control", Key::LControl),
    ("left control", Key::LControl),
    ("right control", Key::RControl),
    ("alt", Key::LMenu),
    ("left alt", Key::LMenu),
    ("right alt", Key::RMenu),
    ("up", Key::Up),
    ("down", Key::Down),
    ("left", Key::Left),
    ("right", Key::Right),
    ("insert", Key::Insert),
    ("delete", Key::Delete),
    ("home", Key::Home),
    ("end", Key::End),
    ("page up", Key::PageUp),
    ("page down", Key::PageDown),
    ("print screen", Key::Snapshot),
    ("scroll lock", Key::Scroll),
    ("pause", Key::Pause),
    ("num lock", Key::NumLock),
    ("`", Key::Tilde),
    ("-", Key::Minus),
    ("=", Key::Plus),
    ("[", Key::BracketLeft),
    ("]", Key::BracketRight),
    ("\\", Key::Backslash),
    (";", Key::Semicolon),
    ("'", Key::Quote),
    (",", Key::Comma),
    (".", Key::Period),
    ("/", Key::Slash),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout that Destiny writes.
    const FILE: &str = "<?xml version=\"1.0\"?>\r\n<body>\r\n\
        \t<namespace name=\"graphics\">\r\n\
        \t\t<cvar name=\"jump\" value=\"9\" />\r\n\t</namespace>\r\n\
        \t<namespace name=\"key bindings\">\r\n\
        \t\t<cvar name=\"fire\" value=\"left mouse button!h\" />\r\n\
        \t\t<cvar name=\"reload\" value=\"unused!middle mouse button\" />\r\n\
        \t\t<cvar name=\"heavy_weapon\" value=\"3!mouse wheel down\" />\r\n\
        \t\t<cvar name=\"primary_weapon\" value=\"mouse wheel up!4\" />\r\n\
        \t\t<cvar name=\"special_weapon\" value=\"unused!mouse wheel up\" />\r\n\
        \t\t<cvar name=\"jump\" value=\"space!unused\" />\r\n\
        \t\t<cvar name=\"air_move\" value=\"unused!unused\" />\r\n\
        \t\t<cvar name=\"move_forward\" value=\"keypad 8!unused\" />\r\n\
        \t\t<cvar name=\"exit\" value=\"shift+escape!unused\" />\r\n\
        \t\t<cvar name=\"broken\" />\r\n\
        \t</namespace>\r\n</body>\r\n";

    #[test]
    fn the_first_key_that_can_be_pressed_counts() {
        let keys = parse(FILE).unwrap();
        let unusable = |name: &str| Some(Bound::Unusable(name.into()));
        for (action, expected) in [
            ("fire", Some(Bound::Key(Key::MouseLeft))),
            ("reload", Some(Bound::Key(Key::MouseMiddle))),
            ("heavy_weapon", Some(Bound::Key(Key::Key3))),
            ("primary_weapon", Some(Bound::Key(Key::Key4))),
            ("special_weapon", unusable("mouse wheel up")),
            ("jump", Some(Bound::Key(Key::Space))),
            ("air_move", None),
            ("move_forward", Some(Bound::Key(Key::Numpad8))),
            ("exit", unusable("shift+escape")),
            ("broken", None),
            ("not in the file", None),
        ] {
            assert_eq!(keys.get(action), expected.as_ref(), "{action}");
        }
    }

    #[test]
    fn names_of_keys() {
        for (name, expected) in [
            ("w", Some(Key::W)),
            ("0", Some(Key::Key0)),
            ("F11", Some(Key::F11)),
            ("f", Some(Key::F)),
            ("keypad 0", Some(Key::Numpad0)),
            ("keypad -", Some(Key::Subtract)),
            ("extra mouse button 2", Some(Key::MouseX2)),
            ("'", Some(Key::Quote)),
            ("left", Some(Key::Left)),
            ("f99", None),
            ("keypad 42", None),
            ("mouse wheel up", None),
            ("\u{e9}", None),
        ] {
            assert_eq!(key(name), expected, "{name}");
        }
        assert_eq!(bound("&"), Some(Bound::Unusable("&".into())));
        let tag = "cvar name=\"a\" value=\"&apos;!&amp;lt;\"";
        assert_eq!(attribute(tag, "value").as_deref(), Some("'!&lt;"));
    }

    #[test]
    fn a_missing_or_damaged_file_is_told_apart_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cvars.xml");
        assert!(matches!(read(&path), Err(KeysError::Missing)));
        let cut = FILE.find("jump\" value=\"space").unwrap();
        let empty = "<body><namespace name=\"key bindings\"></namespace></body>";
        for damaged in ["", "no xml", "<", &FILE[..cut], empty] {
            std::fs::write(&path, damaged).unwrap();
            assert!(matches!(read(&path), Err(KeysError::Damaged)), "{damaged}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
        }
        assert!(matches!(read(dir.path()), Err(KeysError::Unreadable(_))));
        std::fs::write(&path, FILE).unwrap();
        assert!(read(&path).unwrap().get("fire").is_some());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    }

    #[test]
    fn it_is_next_to_destinys_other_settings() {
        let path = default_path().unwrap();
        assert!(path.ends_with("Bungie\\DestinyPC\\prefs\\cvars.xml"));
    }
}
