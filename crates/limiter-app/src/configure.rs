//! Turns the user's settings into engine commands and macro settings.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use limiter_bungie::GUN_LOOKS;
use limiter_core::{Command, Config, ModuleOption, NearSize, ProviderId, Switch};
use limiter_macros::{
    Damage75Config, DialogueConfig, DialogueTrigger, EndOn, FirstInputConfig, FoundSlots, GameKeys,
    GroundSkateConfig, GunIcon, Input, LoadConfig, LoadoutSlot, MenuTiming, Pace, Point, SizeMatch,
    SmoothReleaseConfig, SwapOrder, SwapPorts, SwapProfile, Wish, WishSpeed, WishWallConfig,
};
use limiter_model::{
    BindAction, Chord, DestinyKeys, FoundKey, GameKey, Gun, GunPicture, KeyTarget, OffSword, Port,
    Settings, SwapEnd, SwapPace, SwapProfileId, GUN_PICTURE_SIZE,
};
use serde_json::Value;

use crate::map;
use crate::test_log::Fields;

/// What macros need to know besides the settings.
#[derive(Debug, Default)]
pub struct Found {
    pub keys: Arc<DestinyKeys>,
    /// The user's own pictures.
    pub guns: BTreeMap<Gun, GunPicture>,
    /// Bungie's, one for each of [`GUN_LOOKS`], or none.
    pub icons: Vec<GunPicture>,
}

/// How late Load Manipulation makes each packet. Fixed in BobLimt as well.
const LOAD_DELAY: Duration = Duration::from_secs(6);

fn millis(ms: u32) -> Duration {
    Duration::from_millis(ms.into())
}

fn seconds(secs: f32) -> Duration {
    Duration::try_from_secs_f32(secs).unwrap_or_default()
}

/// 0 = off.
fn optional(secs: f32) -> Option<Duration> {
    Some(seconds(secs)).filter(|time| !time.is_zero())
}

/// 0 = not set.
fn near(size: u32, tolerance: u32) -> Option<NearSize> {
    (size > 0).then_some(NearSize { size, tolerance })
}

fn byte(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

/// Every engine setting. Always the same commands in the same order, so that
/// two lists can be compared to find what changed.
pub fn engine(settings: &Settings) -> Vec<Command> {
    let m = &settings.modules;
    let mut commands: Vec<Command> = [
        Config::Slow3074 {
            inbound: millis(m.p3074.slow_dl_ms),
            outbound: millis(m.p3074.slow_ul_ms),
        },
        Config::Api {
            auto_untick: optional(m.p7500.auto_untick_secs),
        },
        Config::Instance {
            auto_untick: optional(m.p30k.auto_untick_secs),
        },
        Config::RateLimit {
            bytes_per_second: m.p30k.rate_limit_bps,
        },
        Config::Slow30k {
            delay: seconds(m.p30k.slow_delay_secs),
        },
        Config::LoadHold { delay: LOAD_DELAY },
        Config::Ron30k {
            trigger: near(m.ron_30k.trigger_size, m.ron_30k.tolerance),
        },
        Config::AutoJoin {
            start: near(m.auto_join.start_size, m.auto_join.start_tolerance),
            end: near(m.auto_join.end_size, m.auto_join.end_tolerance),
            untick_delay: millis(m.auto_join.untick_delay_ms),
        },
    ]
    .map(Command::Configure)
    .into();
    commands.extend(
        [
            (ModuleOption::PveBuffer, m.p3074.hold.buffering),
            (ModuleOption::PveAutoResync, m.p3074.hold.auto_resync),
            (ModuleOption::PvpBuffer, m.p27k.buffering),
            (ModuleOption::PvpAutoResync, m.p27k.auto_resync),
            (ModuleOption::InstanceBuffer, m.p30k.replay),
            // BobLimt always replays 7500, and has no setting for it.
            (ModuleOption::ApiBuffer, true),
            (ModuleOption::ApiSelfDisable, m.p7500.release_before_error),
        ]
        .map(|(option, on)| Command::SetOption(option, on)),
    );
    for port in Port::ALL {
        let filter = m.size_filters.get(port);
        let provider = map::provider(port);
        commands.push(Command::Configure(Config::SizeFilter {
            provider,
            min: filter.min_size,
            max: filter.max_size,
            invert: filter.invert,
            delay_min: millis(filter.random_min_ms),
            delay_max: millis(filter.random_max_ms),
        }));
        let switch = match provider {
            ProviderId::Xbox3074 => Switch::SizeFilter3074,
            ProviderId::Players27k => Switch::SizeFilter27k,
            ProviderId::Tcp30k => Switch::SizeFilter30k,
            ProviderId::Tcp7500 => Switch::SizeFilter7500,
        };
        commands.push(Command::Set(switch, filter.on));
    }
    commands
}

pub fn load(settings: &Settings) -> LoadConfig {
    let s = &settings.modules.load_manipulation;
    LoadConfig {
        duration: seconds(s.duration_secs),
        auto_on_load: s.auto_every_load,
        let_keepalives_through: s.keepalives,
        ..LoadConfig::default()
    }
}

pub fn dialogue(settings: &Settings) -> DialogueConfig {
    let s = &settings.modules.dialogue_skip;
    DialogueConfig {
        auto: s.enabled,
        trigger: match s.trigger {
            limiter_model::DialogueTrigger::Packet => DialogueTrigger::Packet,
            limiter_model::DialogueTrigger::Screen => DialogueTrigger::Screen,
            limiter_model::DialogueTrigger::Either => DialogueTrigger::Either,
        },
        load_packet: (s.packet_size > 0).then_some(SizeMatch::Near {
            size: s.packet_size,
            tolerance: s.packet_tolerance,
        }),
        load_delay: millis(s.load_delay_ms),
        watch_window: seconds(s.watch_secs),
        trigger_delay: millis(s.trigger_delay_ms),
        auto_focus: s.auto_focus,
        focus_timeout: seconds(s.focus_timeout_secs),
        black_level: byte(s.black_level),
        black_samples: s.black_samples,
        ..DialogueConfig::default()
    }
}

/// One of Destiny's keys: the user's own setting, or else what Destiny's file
/// says. `None` if it is not set or cannot be pressed.
fn game_key(settings: &Settings, found: &Found, key: GameKey) -> Option<Input> {
    let own = map::inputs(settings.game_key(key)).first().copied();
    own.or_else(|| match found.keys.keys.get(&key)? {
        FoundKey::Key(name) => map::inputs(&Chord::new([name.clone()])).first().copied(),
        FoundKey::Unusable(_) => None,
    })
}

/// The first of the keys that Destiny has on something that cannot be pressed,
/// such as the mouse wheel, and that the user has not set here.
pub fn unusable_key<'a>(
    settings: &Settings,
    found: &'a Found,
    keys: &[GameKey],
) -> Option<(GameKey, &'a str)> {
    keys.iter().find_map(|key| match found.keys.keys.get(key)? {
        FoundKey::Unusable(name) if settings.game_key(*key).is_empty() => {
            Some((*key, name.as_str()))
        }
        _ => None,
    })
}

/// The keys that GroundSkate presses with these settings.
pub fn ground_skate_keys(settings: &Settings) -> Vec<GameKey> {
    let s = &settings.modules.ground_skate;
    let mut keys = vec![GameKey::Jump, GameKey::LightAttack, GameKey::AirDive];
    if s.swap_to_sword {
        keys.push(GameKey::Power);
    }
    if s.swap_off_sword {
        keys.push(match s.swap_off_to {
            OffSword::Kinetic => GameKey::Kinetic,
            OffSword::Energy => GameKey::Energy,
        });
    }
    keys
}

/// The keys that Wish Wall presses with these settings.
pub fn wish_wall_keys(settings: &Settings) -> Vec<GameKey> {
    let mut keys = vec![GameKey::Shoot, GameKey::Reload];
    if settings.modules.wish_wall.step_on_plate {
        keys.extend([GameKey::Forward, GameKey::Back]);
    }
    keys
}

fn game_keys(settings: &Settings, found: &Found) -> GameKeys {
    let key = |key| game_key(settings, found, key);
    GameKeys {
        jump: key(GameKey::Jump),
        light_attack: key(GameKey::LightAttack),
        air_dive: key(GameKey::AirDive),
        kinetic: key(GameKey::Kinetic),
        energy: key(GameKey::Energy),
        power: key(GameKey::Power),
        shoot: key(GameKey::Shoot),
        reload: key(GameKey::Reload),
        forward: key(GameKey::Forward),
        back: key(GameKey::Back),
    }
}

pub fn smooth_release(settings: &Settings) -> SmoothReleaseConfig {
    SmoothReleaseConfig {
        enabled: settings.modules.p7500.smooth_release,
    }
}

pub fn ground_skate(settings: &Settings, found: &Found) -> GroundSkateConfig {
    let s = &settings.modules.ground_skate;
    GroundSkateConfig {
        keys: game_keys(settings, found),
        swap_to_sword: s.swap_to_sword,
        swap_off_sword: s.swap_off_sword,
        swap_off_to_kinetic: s.swap_off_to == OffSword::Kinetic,
    }
}

pub fn wish_wall(settings: &Settings, found: &Found) -> WishWallConfig {
    let s = &settings.modules.wish_wall;
    let position = usize::try_from(s.wish).ok().and_then(|w| w.checked_sub(1));
    WishWallConfig {
        wish: position.and_then(|at| Wish::ALL.get(at).copied()),
        sensitivity: (s.sensitivity > 0).then(|| s.sensitivity.into()),
        speed: match s.speed {
            0 | 1 => WishSpeed::Slow,
            2 => WishSpeed::Normal,
            _ => WishSpeed::Fast,
        },
        step_on: s.step_on_plate,
        keys: game_keys(settings, found),
    }
}

/// Everything a gun can look like: the user's own picture first, then Bungie's.
fn looks(found: &Found, gun: Gun) -> Vec<GunIcon> {
    let icons = GUN_LOOKS.iter().zip(&found.icons);
    let icons = icons.filter(|(look, _)| look.gun == gun).map(|(_, i)| i);
    let all = found.guns.get(&gun).into_iter().chain(icons);
    all.filter_map(|picture| GunIcon::new(GUN_PICTURE_SIZE, GUN_PICTURE_SIZE, picture.rgb()).ok())
        .collect()
}

pub fn damage_75(settings: &Settings, found: &Found) -> Damage75Config {
    Damage75Config {
        inventory: inventory_key(settings),
        duality: looks(found, Gun::Duality),
        lorentz: looks(found, Gun::Lorentz),
        untick_after: millis(settings.modules.p7500.damage_75_untick_ms),
    }
}

/// The timer's own hotkeys must not start it.
pub fn first_input(settings: &Settings) -> FirstInputConfig {
    let binds = [
        BindAction::ArmTimer,
        BindAction::PauseTimer,
        BindAction::ResetTimer,
    ];
    let chords = binds
        .into_iter()
        .filter_map(|bind| settings.chord(KeyTarget::Bind(bind)));
    FirstInputConfig {
        ignored: chords.flat_map(map::inputs).collect(),
        ..FirstInputConfig::default()
    }
}

pub fn inventory_key(settings: &Settings) -> Input {
    single(
        &settings.swaps.inventory_key,
        MenuTiming::default().inventory_key,
    )
}

pub fn loadout_key(settings: &Settings) -> Input {
    single(
        &settings.swaps.loadout_key,
        MenuTiming::default().loadout_key,
    )
}

fn single(chord: &Chord, default: Input) -> Input {
    map::inputs(chord).first().copied().unwrap_or(default)
}

/// The keys that open the loadouts, with the usual waits.
pub fn menu(settings: &Settings) -> MenuTiming {
    MenuTiming {
        inventory_key: inventory_key(settings),
        loadout_key: loadout_key(settings),
        ..MenuTiming::default()
    }
}

/// Where the slots were the last time, for the macros.
fn found_slots(settings: &Settings) -> Option<FoundSlots> {
    let found = settings.swaps.found_slots.as_ref()?;
    let point = |p: &limiter_model::WindowPoint| Point { x: p.x, y: p.y };
    Some(FoundSlots {
        version: found.version,
        width: i32::try_from(found.width).ok()?,
        height: i32::try_from(found.height).ok()?,
        points: found.points.iter().map(point).collect(),
    })
}

/// The other way round. `None` if a size makes no sense.
pub fn save_slots(found: FoundSlots) -> Option<limiter_model::FoundSlots> {
    let point = |p: Point| limiter_model::WindowPoint { x: p.x, y: p.y };
    Some(limiter_model::FoundSlots {
        version: found.version,
        width: u32::try_from(found.width).ok()?,
        height: u32::try_from(found.height).ok()?,
        points: found.points.into_iter().map(point).collect(),
    })
}

pub fn swap(settings: &Settings, id: SwapProfileId) -> SwapProfile {
    let p = settings.swaps.get(id);
    let mut profile = SwapProfile {
        order: match p.order {
            limiter_model::SwapOrder::Slots => SwapOrder::Slots,
            limiter_model::SwapOrder::Custom => SwapOrder::Custom(p.custom_order.clone()),
        },
        end_on: match p.end_on {
            SwapEnd::Swaps => EndOn::Swaps {
                count: p.swap_count,
            },
            SwapEnd::Time => EndOn::Time {
                duration: millis(p.duration_ms),
            },
            SwapEnd::Sent => EndOn::Sent {
                count: p.sent_count,
                at_most: millis(p.at_most_ms),
            },
        },
        pace: match p.pace {
            SwapPace::Sent => Pace::Sent,
            SwapPace::Applied => Pace::Applied,
            SwapPace::Fixed => Pace::Fixed,
        },
        click_delay: millis(p.click_delay_ms),
        click_hold: millis(p.click_confirm_ms),
        hover_confirm: p.hover_confirm,
        equip_confirm: p.equip_confirm,
        advanced_delay: p.advanced_delay,
        swap_counter: p.swap_counter,
        watch_point: p.watch_point.map(map::point),
        watch_tolerance: byte(p.watch_tolerance),
        ending_loadout: Some(byte(p.ending_loadout)).filter(|slot| *slot > 0),
        ending_clicks: p.ending_clicks,
        reserve_ending: p.reserve_ending,
        close_inventory: p.close_inventory,
        ports: SwapPorts {
            up_3074: p.port_3074,
            up_27k: p.port_27k,
            down_3074: p.port_3074_dl,
            down_27k: p.port_27k_dl,
            auto_disable_buffering: p.disable_buffering,
            untick_delay: millis(p.release_delay_ms),
            down_extra_delay: millis(p.extra_delay_dl_ms),
        },
        menu: MenuTiming {
            inventory_settle: millis(p.menu_settle_ms),
            loadout_settle: millis(p.loadout_settle_ms),
            ..menu(settings)
        },
        found: found_slots(settings),
        ..SwapProfile::default()
    };
    for (slot, setting) in profile.slots.iter_mut().zip(&p.slots) {
        *slot = LoadoutSlot {
            enabled: setting.enabled,
            // Only used if the slots are not recognised.
            point: setting.point.map(map::point),
        };
    }
    match id {
        SwapProfileId::Numbered(_) => profile,
        SwapProfileId::Skip => profile.without_ports(),
    }
}

/// How a swap runs, for the test log.
pub fn swap_for_test_log(profile: &SwapProfile) -> Fields {
    let millis = |time: Duration| time.as_millis() as u64;
    let mut fields: Fields = match profile.end_on {
        EndOn::Swaps { count } => vec![("end_on", "swaps".into()), ("wanted", count.into())],
        EndOn::Time { duration } => vec![
            ("end_on", "time".into()),
            ("time_ms", millis(duration).into()),
        ],
        EndOn::Sent { count, at_most } => vec![
            ("end_on", "sent".into()),
            ("wanted", count.into()),
            ("at_most_ms", millis(at_most).into()),
        ],
    };
    let pace = match profile.pace {
        Pace::Sent => "sent",
        Pace::Applied => "applied",
        Pace::Fixed => "fixed",
    };
    fields.extend([
        ("pace", pace.into()),
        ("click_delay_ms", millis(profile.click_delay).into()),
        ("watch_tolerance", profile.watch_tolerance.into()),
    ]);
    fields
}

pub fn ground_skate_for_test_log(settings: &Settings) -> Fields {
    let s = &settings.modules.ground_skate;
    let off_to = match s.swap_off_to {
        OffSword::Kinetic => "kinetic",
        OffSword::Energy => "energy",
    };
    vec![
        ("swap_to_sword", s.swap_to_sword.into()),
        ("swap_off_sword", s.swap_off_sword.into()),
        ("swap_off_to", off_to.into()),
    ]
}

/// The settings that matter for tests in the game. Named one by one, so that
/// nothing about the user gets in.
pub fn for_test_log(settings: &Settings) -> Value {
    let object = |fields: Fields| -> Value {
        let fields = fields.into_iter().map(|(name, v)| (name.to_owned(), v));
        Value::Object(fields.collect())
    };
    let swaps = SwapProfileId::ALL.map(|id| {
        let mut fields = vec![("profile", id.label().into())];
        fields.extend(swap_for_test_log(&swap(settings, id)));
        object(fields)
    });
    let untick = settings.modules.p7500.damage_75_untick_ms;
    object(vec![
        ("swaps", swaps.to_vec().into()),
        ("damage_75_untick_ms", untick.into()),
        ("ground_skate", object(ground_skate_for_test_log(settings))),
    ])
}

#[cfg(test)]
mod tests {
    use limiter_macros::{MAX_UNTICK_AFTER, MIN_UNTICK_AFTER, SLOT_COUNT};

    use limiter_model::{PixelPoint, Rgb};

    use super::*;

    #[test]
    fn every_look_of_a_gun_reaches_75_damage_and_the_users_own_comes_first() {
        // Some detail, different for each number.
        let picture = |n: usize| {
            let size = GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3;
            let bytes = (0..size).map(|i| ((i / (7 + n)) * 37 % 251) as u8);
            GunPicture::new(&bytes.collect::<Vec<_>>()).unwrap()
        };
        let icon = |n| GunIcon::new(GUN_PICTURE_SIZE, GUN_PICTURE_SIZE, picture(n).rgb()).unwrap();
        let settings = Settings::default();
        let mut found = Found::default();
        let none = damage_75(&settings, &found);
        assert_eq!(none.untick_after, Damage75Config::default().untick_after);
        let mut later = settings.clone();
        later.modules.p7500.damage_75_untick_ms = 2100;
        let time = damage_75(&later, &found).untick_after;
        assert_eq!(time, Duration::from_millis(2100));
        // The app has the same limits as the macro.
        for (chosen, limit) in [(0, MIN_UNTICK_AFTER), (u32::MAX, MAX_UNTICK_AFTER)] {
            later.modules.p7500.damage_75_untick_ms = chosen;
            later.sanitize();
            assert_eq!(damage_75(&later, &found).untick_after, limit);
        }
        assert!(none.duality.is_empty() && none.lorentz.is_empty());
        found.icons = (0..GUN_LOOKS.len()).map(picture).collect();
        let same = |looks: Vec<GunIcon>, expected: &[usize]| {
            let looks: Vec<_> = looks.iter().map(|look| look.rgb().to_vec()).collect();
            let expected: Vec<_> = expected.iter().map(|n| icon(*n).rgb().to_vec()).collect();
            looks == expected
        };
        let all = damage_75(&settings, &found);
        assert!(same(all.duality, &[0, 1, 2]));
        assert!(same(all.lorentz, &[3, 4, 5]));
        found.guns.insert(Gun::Lorentz, picture(9));
        let all = damage_75(&settings, &found);
        assert!(same(all.duality, &[0, 1, 2]));
        assert!(same(all.lorentz, &[9, 3, 4, 5]));
        // Without Bungie's pictures.
        found.icons.clear();
        assert!(same(damage_75(&settings, &found).lorentz, &[9]));
    }

    #[test]
    fn zero_means_what_the_settings_say() {
        let commands = engine(&Settings::default());
        for config in [
            Config::Api { auto_untick: None },
            Config::Instance { auto_untick: None },
            Config::AutoJoin {
                start: None,
                end: None,
                untick_delay: Duration::ZERO,
            },
        ] {
            assert!(commands.contains(&Command::Configure(config)), "{config:?}");
        }
        let mut settings = Settings::default();
        settings.modules.dialogue_skip.packet_size = 0;
        settings.swaps.profiles[0].ending_loadout = 0;
        assert_eq!(dialogue(&settings).load_packet, None);
        let numbered = SwapProfileId::Numbered(0);
        assert_eq!(swap(&settings, numbered).ending_loadout, None);
    }

    #[test]
    fn only_captured_points_are_points_and_found_slots_are_passed_on() {
        let found = FoundSlots {
            version: FoundSlots::VERSION,
            width: 1920,
            height: 1080,
            points: (0..14).map(|n| Point { x: 200, y: n * 9 }).collect(),
        };
        let mut settings = Settings::default();
        settings.swaps.found_slots = save_slots(found.clone());
        assert_eq!(limiter_model::FoundSlots::VERSION, FoundSlots::VERSION);
        // As it comes back from the file.
        settings.sanitize();
        for id in SwapProfileId::ALL {
            settings.swaps.get_mut(id).slots[1].point = Some(PixelPoint {
                x: 7,
                y: 8,
                color: Rgb(0, 0, 0),
            });
        }
        let captured = Some(Point { x: 7, y: 8 });
        for id in SwapProfileId::ALL {
            let profile = swap(&settings, id);
            assert_eq!(profile.found.as_ref(), Some(&found));
            // No defaults, and none of the found ones.
            let points = profile.slots.iter().map(|slot| slot.point);
            let expected = (0..SLOT_COUNT).map(|index| captured.filter(|_| index == 1));
            assert!(points.eq(expected));
        }
        settings.swaps.found_slots = None;
        assert_eq!(swap(&settings, SwapProfileId::Skip).found, None);
    }

    #[test]
    fn the_pace_is_the_chosen_one() {
        for (chosen, pace) in [
            (SwapPace::Sent, Pace::Sent),
            (SwapPace::Applied, Pace::Applied),
            (SwapPace::Fixed, Pace::Fixed),
        ] {
            let mut settings = Settings::default();
            let id = SwapProfileId::Numbered(0);
            settings.swaps.profiles[0].pace = chosen;
            assert_eq!(swap(&settings, id).pace, pace);
            assert_eq!(swap(&settings, SwapProfileId::Skip).pace, Pace::Sent);
        }
    }

    #[test]
    fn the_wishes_are_the_same_as_in_the_macro() {
        assert_eq!(limiter_model::WISHES, Wish::ALL.map(Wish::name));
        let mut settings = Settings::default();
        let config = |settings: &Settings| wish_wall(settings, &Found::default());
        assert_eq!(config(&settings), WishWallConfig::default());
        let s = &mut settings.modules.wish_wall;
        (s.wish, s.sensitivity, s.speed) = (14, 100, 3);
        let config = config(&settings);
        assert_eq!(config.wish, Some(Wish::CorruptedEggs));
        assert_eq!(config.sensitivity, Some(100.0));
        assert_eq!(config.speed, WishSpeed::Fast);
    }

    #[test]
    fn own_keys_come_before_the_ones_in_destinys_file() {
        let key = |name: &str| FoundKey::Key(name.into());
        let found = Found {
            keys: Arc::new(DestinyKeys {
                keys: [
                    (GameKey::Jump, key("Space")),
                    (GameKey::Reload, key("R")),
                    (GameKey::Back, FoundKey::Unusable("mouse wheel up".into())),
                    (GameKey::Power, FoundKey::Unusable("a+b".into())),
                ]
                .into(),
                problem: None,
            }),
            ..Found::default()
        };
        let mut settings = Settings::default();
        settings.set_chord(KeyTarget::Game(GameKey::Reload), Chord::new(["Numpad4"]));
        let keys = game_keys(&settings, &found);
        assert_eq!(keys.jump, Some(Input::Key(0x20)));
        assert_eq!(keys.reload, Some(Input::Key(0x64)));
        assert_eq!((keys.back, keys.power, keys.shoot), (None, None, None));

        // Only a problem if the macro needs it.
        let unusable = |settings: &Settings, keys: Vec<GameKey>| {
            unusable_key(settings, &found, &keys).map(|(key, _)| key)
        };
        assert_eq!(unusable(&settings, wish_wall_keys(&settings)), None);
        assert_eq!(unusable(&settings, ground_skate_keys(&settings)), None);
        settings.modules.wish_wall.step_on_plate = true;
        settings.modules.ground_skate.swap_to_sword = true;
        let back = unusable(&settings, wish_wall_keys(&settings));
        assert_eq!(back, Some(GameKey::Back));
        let power = unusable(&settings, ground_skate_keys(&settings));
        assert_eq!(power, Some(GameKey::Power));
        settings.set_chord(KeyTarget::Game(GameKey::Back), Chord::new(["S"]));
        assert_eq!(unusable(&settings, wish_wall_keys(&settings)), None);
    }

    #[test]
    fn the_skip_profile_never_holds_ports() {
        let mut settings = Settings::default();
        settings.swaps.skip.port_3074 = true;
        assert!(!swap(&settings, SwapProfileId::Skip).ports.up_3074);
        let numbered = swap(&settings, SwapProfileId::Numbered(0));
        assert!(numbered.ports.up_3074);
    }
}
