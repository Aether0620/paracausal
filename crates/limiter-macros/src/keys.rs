//! The game's own key bindings.

use crate::types::Input;

/// Destiny's key bindings, from its `cvars.xml` or the user's own settings.
/// `None` = not bound, or not known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameKeys {
    /// Jump.
    pub jump: Option<Input>,
    /// Light attack.
    pub light_attack: Option<Input>,
    /// Air dive.
    pub air_dive: Option<Input>,
    /// Kinetic weapon.
    pub kinetic: Option<Input>,
    /// Energy weapon.
    pub energy: Option<Input>,
    /// Power weapon.
    pub power: Option<Input>,
    /// Fire weapon. Wish Wall uses the left button if it is `None`.
    pub shoot: Option<Input>,
    /// Reload. Wish Wall uses R if it is `None`.
    pub reload: Option<Input>,
    /// Move forward. Wish Wall uses W if it is `None`.
    pub forward: Option<Input>,
    /// Move backward. Wish Wall uses S if it is `None`.
    pub back: Option<Input>,
}
