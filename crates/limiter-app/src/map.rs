//! Translation between the types of the crates. Every match lists all cases, so
//! that a new variant anywhere is a compile error here.

use limiter_core::{Command, ModuleOption, ProviderId, Switch};
use limiter_macros as macros;
use limiter_macros::{Input, Module, MouseButton, Point};
use limiter_model::{
    Chord, FileTarget, GameKey, KeyTarget, ModuleId, PixelPoint, Port, Rgb, ScreenRect, Settings,
};
use limiter_platform::dialog::FileKind;
use limiter_platform::hotkeys::{self, Binding};
use limiter_platform::keys::Key;
use limiter_platform::screen;

/// The state machines the app drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MacroId {
    /// A swap profile or a QuickSwap.
    Swap,
    Load,
    ShotSync,
    DripFlush,
    ReleaseShot,
    /// Unticks 7500 for the user.
    SmoothRelease,
    Dialogue,
    GroundSkate,
    WishWall,
    Damage75,
    /// "Test detection" of the loadout slots.
    SlotFinder,
    /// Game Pause.
    Throttle,
    QuickOpen,
    Capture,
    Activity,
    Run,
    FirstInput,
}

impl MacroId {
    pub const ALL: [Self; 17] = [
        Self::Swap,
        Self::Load,
        Self::ShotSync,
        Self::DripFlush,
        Self::ReleaseShot,
        Self::SmoothRelease,
        Self::Dialogue,
        Self::GroundSkate,
        Self::WishWall,
        Self::Damage75,
        Self::SlotFinder,
        Self::Throttle,
        Self::QuickOpen,
        Self::Capture,
        Self::Activity,
        Self::Run,
        Self::FirstInput,
    ];
}

/// What a module on the Modules page does when used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// Flips a switch in the engine.
    Switch(Switch),
    /// Sends one command to the engine.
    Send(Command),
    /// Starts or stops a macro.
    Macro(MacroId),
    GamePause,
}

pub fn work(module: ModuleId) -> Work {
    match module {
        ModuleId::Dl3074 => Work::Switch(Switch::PveInbound),
        ModuleId::Ul3074 => Work::Switch(Switch::PveOutbound),
        ModuleId::SlowUl3074 => Work::Switch(Switch::PveSlowOutbound),
        ModuleId::SlowDl3074 => Work::Switch(Switch::PveSlowInbound),
        ModuleId::AltDl3074 => Work::Switch(Switch::PveAltInbound),
        ModuleId::AltUl3074 => Work::Switch(Switch::PveAltOutbound),
        ModuleId::Reinject3074 => Work::Send(Command::Flush {
            provider: ProviderId::Xbox3074,
            inbound: None,
        }),
        ModuleId::Perma3074 => Work::Switch(Switch::Perma),
        ModuleId::Motes3074 => Work::Switch(Switch::Motes),
        ModuleId::Dl27k => Work::Switch(Switch::PvpInbound),
        ModuleId::Ul27k => Work::Switch(Switch::PvpOutbound),
        ModuleId::AltDl27k => Work::Switch(Switch::PvpAltInbound),
        ModuleId::AltUl27k => Work::Switch(Switch::PvpAltOutbound),
        ModuleId::Revive27k => Work::Switch(Switch::Revive),
        ModuleId::Solo27k => Work::Switch(Switch::Solo),
        ModuleId::Block7500 => Work::Switch(Switch::Api),
        ModuleId::Weasel => Work::Send(Command::Reset7500),
        ModuleId::ReleaseShot7500 => Work::Macro(MacroId::ReleaseShot),
        ModuleId::Block30k => Work::Switch(Switch::Instance),
        ModuleId::RateLimit30k => Work::Switch(Switch::RateLimit),
        ModuleId::Slow30k => Work::Switch(Switch::Slow30k),
        ModuleId::Super30k => Work::Switch(Switch::Super30k),
        ModuleId::Ron30k => Work::Switch(Switch::Ron30k),
        ModuleId::AutoJoin => Work::Switch(Switch::AutoJoin),
        ModuleId::Timed30k => Work::Switch(Switch::Timed30k),
        ModuleId::Infinite30k => Work::Switch(Switch::Infinite30k),
        ModuleId::FourthDeploy => Work::Switch(Switch::Deploy30k),
        ModuleId::Reconnect30k => Work::Send(Command::Reconnect),
        ModuleId::LoadManipulation => Work::Macro(MacroId::Load),
        ModuleId::ShotSync => Work::Macro(MacroId::ShotSync),
        ModuleId::DripFlush => Work::Macro(MacroId::DripFlush),
        ModuleId::GamePause => Work::GamePause,
        ModuleId::DialogueSkip => Work::Macro(MacroId::Dialogue),
        ModuleId::GroundSkate => Work::Macro(MacroId::GroundSkate),
        ModuleId::WishWall => Work::Macro(MacroId::WishWall),
        ModuleId::Damage75 => Work::Macro(MacroId::Damage75),
    }
}

/// What a macro's module is in the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Switch(Switch),
    Option(ModuleOption),
}

/// `None` for combinations the engine does not have. No macro uses those.
pub fn control(module: Module) -> Option<Control> {
    use macros::Direction::{Down, Up};
    use macros::Port::{P27K, P3074, P30K, P7500};
    let switch = match module {
        Module::Block(P3074, Down) => Switch::PveInbound,
        Module::Block(P3074, Up) => Switch::PveOutbound,
        Module::Block(P27K, Down) => Switch::PvpInbound,
        Module::Block(P27K, Up) => Switch::PvpOutbound,
        Module::Block(P30K, Down) => Switch::Instance,
        Module::Block(P7500, Down) => Switch::Api,
        Module::Slow(P3074, Down) => Switch::PveSlowInbound,
        Module::Slow(P3074, Up) => Switch::PveSlowOutbound,
        Module::LoadHold => Switch::LoadHold,
        Module::Buffering(port) => {
            return Some(Control::Option(match port {
                P3074 => ModuleOption::PveBuffer,
                P27K => ModuleOption::PvpBuffer,
                P30K => ModuleOption::InstanceBuffer,
                P7500 => ModuleOption::ApiBuffer,
            }))
        }
        Module::PassKeepalives => return Some(Control::Option(ModuleOption::LoadKeepalives)),
        Module::Block(P30K | P7500, Up) | Module::Slow(P27K | P30K | P7500, Down | Up) => {
            return None
        }
    };
    Some(Control::Switch(switch))
}

/// The macros' name for a switch, if they know it.
pub fn macro_switch(switch: Switch) -> Option<Module> {
    use macros::Direction::{Down, Up};
    use macros::Port::{P27K, P3074, P30K, P7500};
    match switch {
        Switch::PveInbound => Some(Module::Block(P3074, Down)),
        Switch::PveOutbound => Some(Module::Block(P3074, Up)),
        Switch::PveSlowInbound => Some(Module::Slow(P3074, Down)),
        Switch::PveSlowOutbound => Some(Module::Slow(P3074, Up)),
        Switch::PvpInbound => Some(Module::Block(P27K, Down)),
        Switch::PvpOutbound => Some(Module::Block(P27K, Up)),
        Switch::Instance => Some(Module::Block(P30K, Down)),
        Switch::Api => Some(Module::Block(P7500, Down)),
        Switch::LoadHold => Some(Module::LoadHold),
        Switch::Revive
        | Switch::Solo
        | Switch::Perma
        | Switch::Motes
        | Switch::PveAltInbound
        | Switch::PveAltOutbound
        | Switch::PvpAltInbound
        | Switch::PvpAltOutbound
        | Switch::RateLimit
        | Switch::Slow30k
        | Switch::Timed30k
        | Switch::Infinite30k
        | Switch::Deploy30k
        | Switch::Super30k
        | Switch::Ron30k
        | Switch::AutoJoin
        | Switch::SizeFilter3074
        | Switch::SizeFilter27k
        | Switch::SizeFilter30k
        | Switch::SizeFilter7500 => None,
    }
}

/// The macros' name for an option, if they know it.
pub fn macro_option(option: ModuleOption) -> Option<Module> {
    match option {
        ModuleOption::PveBuffer => Some(Module::Buffering(macros::Port::P3074)),
        ModuleOption::PvpBuffer => Some(Module::Buffering(macros::Port::P27K)),
        ModuleOption::InstanceBuffer => Some(Module::Buffering(macros::Port::P30K)),
        ModuleOption::ApiBuffer => Some(Module::Buffering(macros::Port::P7500)),
        ModuleOption::LoadKeepalives => Some(Module::PassKeepalives),
        ModuleOption::PveAutoResync
        | ModuleOption::PvpAutoResync
        | ModuleOption::ApiSelfDisable => None,
    }
}

/// Port and name of a switch in the log. `None` if the log has the macro that
/// uses it instead.
pub fn logged(switch: Switch) -> Option<(Port, &'static str)> {
    let port = port(switch.module().provider());
    match switch {
        Switch::LoadHold => None,
        Switch::SizeFilter3074
        | Switch::SizeFilter27k
        | Switch::SizeFilter30k
        | Switch::SizeFilter7500 => Some((port, "Size filter")),
        _ => {
            let mut modules = ModuleId::ALL.iter();
            let module = modules.find(|module| work(**module) == Work::Switch(switch))?;
            Some((port, module.label()))
        }
    }
}

pub fn port(provider: ProviderId) -> Port {
    match provider {
        ProviderId::Xbox3074 => Port::P3074,
        ProviderId::Players27k => Port::P27k,
        ProviderId::Tcp30k => Port::P30k,
        ProviderId::Tcp7500 => Port::P7500,
    }
}

pub fn provider(port: Port) -> ProviderId {
    match port {
        Port::P3074 => ProviderId::Xbox3074,
        Port::P27k => ProviderId::Players27k,
        Port::P30k => ProviderId::Tcp30k,
        Port::P7500 => ProviderId::Tcp7500,
    }
}

pub fn macro_port(provider: ProviderId) -> macros::Port {
    match provider {
        ProviderId::Xbox3074 => macros::Port::P3074,
        ProviderId::Players27k => macros::Port::P27K,
        ProviderId::Tcp30k => macros::Port::P30K,
        ProviderId::Tcp7500 => macros::Port::P7500,
    }
}

pub fn provider_of(port: macros::Port) -> ProviderId {
    match port {
        macros::Port::P3074 => ProviderId::Xbox3074,
        macros::Port::P27K => ProviderId::Players27k,
        macros::Port::P30K => ProviderId::Tcp30k,
        macros::Port::P7500 => ProviderId::Tcp7500,
    }
}

pub fn is_inbound(direction: macros::Direction) -> bool {
    match direction {
        macros::Direction::Down => true,
        macros::Direction::Up => false,
    }
}

pub fn macro_direction(inbound: bool) -> macros::Direction {
    if inbound {
        macros::Direction::Down
    } else {
        macros::Direction::Up
    }
}

pub fn key(input: Input) -> Key {
    match input {
        Input::Key(code) => Key::from_code(code),
        Input::Mouse(MouseButton::Left) => Key::MouseLeft,
        Input::Mouse(MouseButton::Right) => Key::MouseRight,
        Input::Mouse(MouseButton::Middle) => Key::MouseMiddle,
        Input::Mouse(MouseButton::X1) => Key::MouseX1,
        Input::Mouse(MouseButton::X2) => Key::MouseX2,
    }
}

pub fn input(key: Key) -> Input {
    match key {
        Key::MouseLeft => Input::Mouse(MouseButton::Left),
        Key::MouseRight => Input::Mouse(MouseButton::Right),
        Key::MouseMiddle => Input::Mouse(MouseButton::Middle),
        Key::MouseX1 => Input::Mouse(MouseButton::X1),
        Key::MouseX2 => Input::Mouse(MouseButton::X2),
        // Not a closed list: any virtual-key code is a key. The code also
        // tells Enter from Numpad Enter, which matters to nobody in between.
        key => Input::Key(key.code()),
    }
}

/// All inputs of a chord. Unknown names are left out.
pub fn inputs(chord: &Chord) -> Vec<Input> {
    let keys = chord.keys().iter().filter_map(|name| Key::from_name(name));
    keys.map(input).collect()
}

pub fn chord(chord: &hotkeys::Chord) -> Chord {
    Chord::new(chord.names())
}

/// Every hotkey to register.
pub fn bindings(settings: &Settings) -> Vec<Binding> {
    let anywhere = settings.general.background_binds;
    settings
        .hotkeys()
        .into_iter()
        .filter_map(|(target, chord)| {
            Some(Binding {
                id: target.id(),
                chord: hotkeys::Chord::from_names(chord.keys())?,
                game_focus_only: !anywhere && !is_pause(target),
            })
        })
        .collect()
}

/// Game Pause must work anywhere, or nothing could unfreeze the game.
fn is_pause(target: KeyTarget) -> bool {
    target == KeyTarget::Bind(limiter_model::BindAction::Module(ModuleId::GamePause))
}

pub fn macro_color(color: screen::Rgb) -> macros::Rgb {
    let screen::Rgb { r, g, b } = color;
    macros::Rgb { r, g, b }
}

pub fn point(point: PixelPoint) -> Point {
    Point {
        x: point.x,
        y: point.y,
    }
}

pub fn pixel_point(point: Point, color: Option<macros::Rgb>) -> PixelPoint {
    let color = color.map_or(Rgb(0, 0, 0), |c| Rgb(c.r, c.g, c.b));
    PixelPoint {
        x: point.x,
        y: point.y,
        color,
    }
}

pub fn rect(rect: screen::ScreenRect) -> ScreenRect {
    let screen::ScreenRect {
        x,
        y,
        width,
        height,
    } = rect;
    ScreenRect {
        x,
        y,
        width,
        height,
    }
}

pub fn screen_rect(rect: ScreenRect) -> screen::ScreenRect {
    let ScreenRect {
        x,
        y,
        width,
        height,
    } = rect;
    screen::ScreenRect {
        x,
        y,
        width,
        height,
    }
}

/// The area that a window covers, for the macros.
pub fn macro_area(rect: ScreenRect) -> macros::Area {
    let size = |size: u32| i32::try_from(size).unwrap_or(i32::MAX);
    macros::Area {
        x: rect.x,
        y: rect.y,
        width: size(rect.width),
        height: size(rect.height),
    }
}

/// `None` for negative sizes.
pub fn area_rect(area: macros::Area) -> Option<screen::ScreenRect> {
    Some(screen::ScreenRect {
        x: area.x,
        y: area.y,
        width: u32::try_from(area.width).ok()?,
        height: u32::try_from(area.height).ok()?,
    })
}

/// Destiny's name for the action in its settings file. `None` for the keys
/// that are not in there.
pub fn destiny_name(key: GameKey) -> Option<&'static str> {
    Some(match key {
        GameKey::Inventory | GameKey::Loadouts => return None,
        GameKey::Jump => "jump",
        GameKey::LightAttack => "light_attack",
        GameKey::AirDive => "air_move",
        GameKey::Kinetic => "primary_weapon",
        GameKey::Energy => "special_weapon",
        GameKey::Power => "heavy_weapon",
        GameKey::Shoot => "fire",
        GameKey::Reload => "reload",
        GameKey::Forward => "move_forward",
        GameKey::Back => "move_backward",
    })
}

/// Title and file type of an open-file dialog.
pub fn dialog(target: FileTarget) -> (&'static str, FileKind) {
    match target {
        FileTarget::WindowBackground => ("Choose a background", FileKind::Image),
        FileTarget::TickSound => ("Choose a sound", FileKind::Sound),
        FileTarget::BadgeIcon(_) => ("Choose a badge icon", FileKind::Image),
        FileTarget::CrosshairImage => ("Choose a crosshair", FileKind::Image),
        FileTarget::Script => ("Add a script", FileKind::Script),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use limiter_model::{BindAction, SwapProfileId};

    #[test]
    fn switches_and_options_survive_the_way_through_the_macros() {
        for module in ModuleId::ALL {
            if let Work::Switch(switch) = work(*module) {
                if let Some(name) = macro_switch(switch) {
                    assert_eq!(control(name), Some(Control::Switch(switch)));
                }
            }
        }
        for option in [
            ModuleOption::PveBuffer,
            ModuleOption::PvpBuffer,
            ModuleOption::InstanceBuffer,
            ModuleOption::ApiBuffer,
            ModuleOption::LoadKeepalives,
        ] {
            let name = macro_option(option).unwrap();
            assert_eq!(control(name), Some(Control::Option(option)));
        }
    }

    #[test]
    fn keys_and_buttons_survive_both_ways() {
        for vk in 1..0xFF {
            let original = Key::from_vk(vk);
            assert_eq!(key(input(original)), original);
        }
        assert_eq!(key(input(Key::NumpadEnter)), Key::NumpadEnter);
        assert_ne!(input(Key::NumpadEnter), input(Key::Return));
        assert_ne!(input(Key::Numpad4), input(Key::Left));
        assert_eq!(input(Key::from_vk(1)), Input::Mouse(MouseButton::Left));
        assert_eq!(input(Key::from_vk(6)), Input::Mouse(MouseButton::X2));
    }

    #[test]
    fn ports_survive_both_ways() {
        for id in ProviderId::ALL {
            assert_eq!(provider(port(id)), id);
            assert_eq!(provider_of(macro_port(id)), id);
        }
    }

    #[test]
    fn only_game_pause_works_without_focus() {
        let mut settings = Settings::default();
        let pause = KeyTarget::Bind(BindAction::Module(ModuleId::GamePause));
        let block = KeyTarget::Bind(BindAction::Module(ModuleId::Dl3074));
        let swap = KeyTarget::Swap(SwapProfileId::Numbered(0));
        for (target, name) in [(pause, "F5"), (block, "F6"), (swap, "F7")] {
            settings.set_chord(target, Chord::new([name]));
        }
        let focus_only = |settings: &Settings| -> Vec<(String, bool)> {
            let list = bindings(settings).into_iter();
            list.map(|b| (b.id, b.game_focus_only)).collect()
        };
        let list = focus_only(&settings);
        assert_eq!(list.len(), 3);
        for (id, only) in list {
            assert_eq!(only, id != pause.id(), "{id}");
        }
        settings.general.background_binds = true;
        assert!(focus_only(&settings).iter().all(|(_, only)| !only));
    }
}
