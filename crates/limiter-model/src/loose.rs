//! Forgiving deserialisation for settings.
//!
//! A settings file may be old, newer than this build, or hand-edited. Each
//! field is read on its own: a missing or unreadable field keeps its default,
//! an unknown field is ignored, and a number outside its range is clamped.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

/// Reads `value` into `target`, leaving `target` unchanged if it cannot be
/// read. `range` is empty, or `[min, max]` for numbers.
pub(crate) fn load<T: Serialize + DeserializeOwned>(target: &mut T, value: Value, range: &[f64]) {
    if let (&[min, max], Some(number)) = (range, value.as_f64()) {
        let number = number.clamp(min, max);
        let parsed = serde_json::from_value(Value::from(number))
            .or_else(|_| serde_json::from_value(Value::from(number.round() as i64)));
        if let Ok(parsed) = parsed {
            *target = parsed;
        }
        return;
    }
    // Merge objects over the current value, so that a partly filled object
    // keeps the defaults of its parent rather than those of its own type.
    let value = match (value, serde_json::to_value(&*target)) {
        (Value::Object(new), Ok(Value::Object(mut base))) => {
            base.extend(new);
            Value::Object(base)
        }
        (value, _) => value,
    };
    if let Ok(parsed) = serde_json::from_value(value) {
        *target = parsed;
    }
}

/// Defines a settings struct with a default (and optional `in min, max`
/// range) per field, and the forgiving `Deserialize` described above.
/// `=> path` names a function that repairs the whole value after loading. A
/// second one changes the raw values of an old file before they are read.
macro_rules! settings {
    (
        $(#[$meta:meta])*
        pub struct $name:ident $(=> $repair:path $(, $migrate:path)?)? {
            $(
                $(#[$field_meta:meta])*
                $field:ident: $ty:ty = $default:expr $(, in $min:expr, $max:expr)?;
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, serde::Serialize)]
        pub struct $name {
            $( $(#[$field_meta])* pub $field: $ty, )*
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $( $field: $default, )* }
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
                let value = <serde_json::Value as serde::Deserialize>::deserialize(de)?;
                let mut out = Self::default();
                if let serde_json::Value::Object(mut map) = value {
                    $($( $migrate(&mut map); )?)?
                    $(
                        if let Some(value) = map.remove(stringify!($field)) {
                            let range: &[f64] = &[$(f64::from($min), f64::from($max))?];
                            $crate::loose::load(&mut out.$field, value, range);
                        }
                    )*
                }
                $( $repair(&mut out); )?
                Ok(out)
            }
        }
    };
}
pub(crate) use settings;
