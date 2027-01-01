//! The instance display on the Home page.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Text that must never be shown, logged or saved as it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text itself. Only for using it, not for any output.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// What the 30K connection says about the current instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceState {
    /// `None` = not in an instance.
    pub since: Option<Instant>,
    /// The connection was already there when it was first seen, so the
    /// instance is older than `since`.
    pub joined_late: bool,
    /// For the screen only: do not log or save it.
    pub server: Option<String>,
}

/// How the lookups at Bungie are going.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BungieStatus {
    #[default]
    NoKey,
    NoName,
    /// The name is not of the form `Name#1234`.
    BadName,
    /// Nothing is looked up before Destiny runs.
    Waiting,
    Loading,
    Ready,
    WrongKey,
    NameNotFound,
    Private,
    Offline,
    Maintenance,
    RateLimited,
    /// Bungie answered with something else.
    Failed,
}

impl BungieStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoKey => "no key",
            Self::NoName => "no name",
            Self::BadName => "check the name",
            Self::Waiting => "waiting",
            Self::Loading => "loading",
            Self::Ready => "connected",
            Self::WrongKey => "wrong key",
            Self::NameNotFound => "name not found",
            Self::Private => "private",
            Self::Offline => "no answer",
            Self::Maintenance => "maintenance",
            Self::RateLimited => "rate limited",
            Self::Failed => "error",
        }
    }

    /// What it means for the user.
    pub fn help(self) -> &'static str {
        match self {
            Self::NoKey => "turn on Bungie lookups in General > Bungie",
            Self::NoName => "enter your Bungie name in General > Bungie",
            Self::BadName => "write the name with its number, like Name#1234",
            Self::Waiting => "starts when Destiny runs",
            Self::Loading => "asking Bungie",
            Self::Ready => "",
            Self::WrongKey => "Bungie does not accept this API key",
            Self::NameNotFound => "Bungie knows no Destiny player with this name",
            Self::Private => "the profile is private or not available",
            Self::Offline => "Bungie could not be reached, trying again",
            Self::Maintenance => "Bungie's services are down for now",
            Self::RateLimited => "too many requests, waiting as Bungie asks",
            Self::Failed => "Bungie answered with an error, trying again",
        }
    }
}

/// What the user is doing according to Bungie.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BungieActivity {
    #[default]
    Unknown,
    /// Bungie leaves it out, such as for a private profile.
    Unavailable,
    /// In orbit or not in the game.
    None,
    In {
        /// `None` while it is being looked up.
        name: Option<String>,
        started: Option<SystemTime>,
    },
}

/// A weapon that a player used in a run. `None` is what Bungie does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunWeapon {
    /// Bungie's number for the kind of weapon.
    pub hash: u32,
    /// `None` until it is looked up, which only happens for the player that the
    /// user opened.
    pub name: Option<String>,
    pub kills: Option<u32>,
    pub precision_kills: Option<u32>,
}

/// A player in the results of a run. `None` is what Bungie does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunPlayer {
    pub name: String,
    /// The player whose runs these are.
    pub is_user: bool,
    /// Such as `Warlock`. May be empty.
    pub class: String,
    /// Stayed until the activity was completed.
    pub completed: Option<bool>,
    pub time_played: Option<Duration>,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
    pub assists: Option<u32>,
    pub precision_kills: Option<u32>,
    pub grenade_kills: Option<u32>,
    pub melee_kills: Option<u32>,
    pub super_kills: Option<u32>,
    /// Most kills first.
    pub weapons: Vec<RunWeapon>,
}

/// What the report of a run says besides what a [`BungieRun`] has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunDetails {
    /// Whether it was started from the beginning. `None` if it is not known.
    pub from_start: Option<bool>,
    /// The user comes first.
    pub players: Vec<RunPlayer>,
}

/// The post-game carnage report of a run. It is only asked for when the user
/// opens the run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RunReport {
    #[default]
    NotAsked,
    Loading,
    /// Why there is none, for the user.
    Failed(String),
    Ready(Arc<RunDetails>),
}

/// Most recent runs, whoever of the user's characters was in them.
pub const MAX_RUNS: usize = 50;

/// One of the user's last activities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BungieRun {
    pub id: i64,
    /// `None` while it is being looked up.
    pub name: Option<String>,
    pub started: Option<SystemTime>,
    pub duration: Option<Duration>,
    /// Such as `Completed` or `Defeat`.
    pub result: Option<String>,
    /// Whether the user completed it, also for a defeat.
    pub completed: Option<bool>,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
    pub report: RunReport,
}

/// Whether the recent runs could be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HistoryState {
    #[default]
    NotLoaded,
    Loading,
    Ready,
    Unavailable,
}

/// Everything that comes from Bungie.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BungieState {
    pub status: BungieStatus,
    pub activity: BungieActivity,
    /// Names. `None` if Bungie does not say.
    pub fireteam: Option<Vec<String>>,
    /// When Bungie made the data about the activity and the fireteam.
    pub updated: Option<SystemTime>,
    pub history: HistoryState,
    /// Newest first. One that the user has opened stays, so there can be one more
    /// than [`MAX_RUNS`]. See [`BungieState::shown_runs`].
    pub runs: Vec<BungieRun>,
}

impl BungieState {
    /// The last runs, or only those the user completed.
    pub fn shown_runs(&self, only_completed: bool) -> impl Iterator<Item = &BungieRun> {
        let runs = self.runs.iter().take(MAX_RUNS);
        runs.filter(move |run| !only_completed || run.completed == Some(true))
    }
}
