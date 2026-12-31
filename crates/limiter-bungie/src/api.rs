//! Requests and answers. Checked against version 2.21.9 of Bungie's
//! specification, <https://bungie-net.github.io/multi/index.html>. The keys in
//! the lists of statistics (`completed`, `standing` and so on) are not part of
//! it.
//!
//! Answers are read leniently: a missing field is never an error.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use limiter_model::{RunPlayer, Secret};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A request to Bungie. It cannot name another host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    /// Starts with `/Platform/`.
    pub path: String,
    /// JSON.
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// There was no usable answer. Deliberately without details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreachable;

pub trait Transport: Send {
    /// Sends the request with the key in the `X-API-Key` header, and never
    /// follows a redirect.
    fn send(&mut self, request: &Request, key: &Secret) -> Result<Response, Unreachable>;
}

/// The key, if the text can be one. Only letters and digits, so that it is safe
/// in a header.
pub fn parse_key(text: &str) -> Option<Secret> {
    let key = text.trim();
    let valid = (16..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric());
    valid.then(|| Secret::new(key))
}

/// Splits `Name#1234`.
pub fn parse_name(text: &str) -> Option<(&str, u16)> {
    let (name, code) = text.trim().rsplit_once('#')?;
    let (name, code) = (name.trim(), code.trim());
    let valid = !name.is_empty()
        && (1..=4).contains(&code.len())
        && code.bytes().all(|b| b.is_ascii_digit());
    if !valid {
        return None;
    }
    Some((name, code.parse().ok()?))
}

/// A Destiny account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub platform: i64,
    pub id: i64,
}

fn get(path: String) -> Request {
    Request {
        method: Method::Get,
        path: format!("/Platform/Destiny2/{path}"),
        body: None,
    }
}

/// `Destiny2.SearchDestinyPlayerByBungieName`. It only looks a name up.
pub fn search(name: &str, code: u16) -> Request {
    let body = json!({ "displayName": name, "displayNameCode": code });
    Request {
        method: Method::Post,
        path: "/Platform/Destiny2/SearchDestinyPlayerByBungieName/All/".into(),
        body: Some(body.to_string()),
    }
}

/// `Destiny2.GetProfile`.
pub fn profile(member: &Member, components: &str) -> Request {
    let Member { platform, id } = member;
    get(format!("{platform}/Profile/{id}/?components={components}"))
}

/// `Destiny2.GetDestinyEntityDefinition`.
pub fn activity(hash: u32) -> Request {
    get(format!("Manifest/DestinyActivityDefinition/{hash}/"))
}

/// `Destiny2.GetActivityHistory`.
pub fn history(member: &Member, character: i64, count: usize) -> Request {
    let Member { platform, id } = member;
    get(format!(
        "{platform}/Account/{id}/Character/{character}/Stats/Activities/?count={count}&page=0"
    ))
}

/// `Destiny2.GetPostGameCarnageReport`.
pub fn report(id: i64) -> Request {
    get(format!("Stats/PostGameCarnageReport/{id}/"))
}

/// Why there is no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    WrongKey,
    NotFound,
    Private,
    RateLimited,
    Maintenance,
    Offline,
    Unexpected,
}

/// Reads the wrapper around every answer. Also returns how long Bungie asks to
/// wait, which it can do in any answer.
pub fn unwrap(answer: Result<Response, Unreachable>) -> (Result<Value, Failure>, Duration) {
    let Ok(Response { status, body }) = answer else {
        return (Err(Failure::Offline), Duration::ZERO);
    };
    let Ok(mut answer) = serde_json::from_slice::<Value>(&body) else {
        // Not from the API itself, such as a page about maintenance.
        let failure = match status {
            429 => Failure::RateLimited,
            502..=504 => Failure::Maintenance,
            _ => Failure::Unexpected,
        };
        return (Err(failure), Duration::ZERO);
    };
    let seconds = int(&answer["ThrottleSeconds"]).unwrap_or(0);
    let wait = Duration::from_secs(u64::try_from(seconds).unwrap_or(0).min(3600));
    // Names from the list Exceptions.PlatformErrorCodes.
    let failure = match int(&answer["ErrorCode"]) {
        Some(1) if (200..300).contains(&status) => {
            return (Ok(answer["Response"].take()), wait);
        }
        // SystemDisabled
        Some(5) => Failure::Maintenance,
        // ThrottleLimitExceeded and its variants, the Per...Exceeded codes,
        // DestinyThrottledByGameServer
        Some(31 | 35..=37 | 51 | 54..=57 | 1672) => Failure::RateLimited,
        // UserCannotResolveCentralAccount, DestinyAccountNotFound,
        // DestinyCharacterNotFound, DestinyPGCRNotFound
        Some(217 | 1601 | 1620 | 1653) => Failure::NotFound,
        // DestinyPrivacyRestriction
        Some(1665) => Failure::Private,
        // ApiInvalidOrExpiredKey, ApiKeyMissingFromRequest,
        // ApplicationDisabled, OriginHeaderDoesNotMatchKey
        Some(2101..=2103 | 2107) => Failure::WrongKey,
        _ if status == 429 => Failure::RateLimited,
        _ if status == 503 => Failure::Maintenance,
        _ => Failure::Unexpected,
    };
    (Err(failure), wait)
}

/// A number. Bungie sends 64-bit ones as text.
pub fn int(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|n| n as i64))
        .or_else(|| value.as_str()?.parse().ok())
}

pub fn hash(value: &Value) -> Option<u32> {
    int(value).and_then(|n| u32::try_from(n).ok())
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|t| !t.is_empty())
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// Reads a UTC time such as `2026-12-31T07:30:38Z`, without the fraction.
pub fn time(value: &Value) -> Option<SystemTime> {
    let text = value.as_str()?;
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970, counting years from March so that a leap day is last.
    let year = if month <= 2 { year - 1 } else { year };
    let month = (month + 9) % 12;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    let seconds = (days - 719_468) * 86_400 + hour * 3600 + minute * 60 + second;
    // Also leaves out year 1, which stands for "never".
    let seconds = u64::try_from(seconds).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

/// The accounts found, without those that cross save has replaced.
pub fn members(found: &Value) -> Vec<Member> {
    let read = |card: &Value| {
        let member = Member {
            platform: int(&card["membershipType"])?,
            id: int(&card["membershipId"])?,
        };
        let replaced_by = int(&card["crossSaveOverride"]).unwrap_or(0);
        Some((replaced_by == 0 || replaced_by == member.platform, member))
    };
    let all: Vec<_> = list(found).iter().filter_map(read).collect();
    let any = all.iter().any(|(active, _)| *active);
    let used = all.into_iter().filter(|(active, _)| *active || !any);
    used.map(|(_, member)| member).collect()
}

/// When the account was last played and its characters. `None` if hidden.
pub fn characters(profile: &Value) -> Option<(SystemTime, Vec<i64>)> {
    let data = profile["profile"]["data"].as_object()?;
    let characters = data.get("characterIds").map_or(&[][..], list);
    let played = data.get("dateLastPlayed").and_then(time);
    Some((
        played.unwrap_or(SystemTime::UNIX_EPOCH),
        characters.iter().filter_map(int).collect(),
    ))
}

/// Components 204 and 1000 of a profile.
#[derive(Debug, Default, PartialEq)]
pub struct Live {
    /// The current activity of the character that was played last. The hash is 0
    /// for none. `None` if Bungie leaves it out.
    pub activity: Option<(u32, Option<SystemTime>)>,
    pub fireteam: Option<Vec<String>>,
    pub updated: Option<SystemTime>,
}

pub fn live(profile: &Value) -> Live {
    let characters = profile["characterActivities"]["data"].as_object();
    let newest = characters.and_then(|characters| {
        let read = |c: &Value| {
            let started = time(&c["dateActivityStarted"]);
            (started, hash(&c["currentActivityHash"]).unwrap_or(0))
        };
        characters.values().map(read).max_by_key(|(at, _)| *at)
    });
    let party = list(&profile["profileTransitoryData"]["data"]["partyMembers"]);
    let name = |member: &Value| {
        text(&member["displayName"])
            .unwrap_or("Unknown player")
            .to_owned()
    };
    // The transitory data has a time of its own. The older one counts.
    let times = [
        "responseMintedTimestamp",
        "secondaryComponentsMintedTimestamp",
    ];
    Live {
        activity: newest.map(|(started, hash)| (hash, started)),
        fireteam: (!party.is_empty()).then(|| party.iter().map(name).collect()),
        updated: times.iter().filter_map(|t| time(&profile[t])).min(),
    }
}

/// The name of an activity. Empty for orbit and the like.
pub fn activity_name(definition: &Value) -> String {
    ["originalDisplayProperties", "displayProperties"]
        .iter()
        .find_map(|p| text(&definition[p]["name"]))
        .unwrap_or_default()
        .to_owned()
}

/// How a run went for one player. Used in histories and in reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub duration: Option<Duration>,
    pub result: Option<String>,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
}

impl Outcome {
    /// Adds another part of the same run: the player came back or changed the
    /// character. What one of them does not say is taken from the other.
    ///
    /// A standing counts before completed or not, and victory before defeat.
    /// Without one, the run is completed if any part is. The duration is that of
    /// the whole activity in every part, so the longest one counts.
    pub fn add(&mut self, other: Self) {
        let rank = |result: &Option<String>| match result.as_deref() {
            None => 0,
            Some(NOT_COMPLETED) => 1,
            Some(COMPLETED) => 2,
            Some("Victory") => 4,
            Some(_) => 3,
        };
        if rank(&other.result) > rank(&self.result) {
            self.result = other.result;
        }
        self.duration = self.duration.max(other.duration);
        self.kills = sum(self.kills, other.kills);
        self.deaths = sum(self.deaths, other.deaths);
    }
}

/// Unknown only if both are.
fn sum(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        _ => a.or(b),
    }
}

const COMPLETED: &str = "Completed";
const NOT_COMPLETED: &str = "Not completed";

fn outcome(values: &Value) -> Outcome {
    let value = |name: &str| values[name]["basic"]["value"].as_f64();
    let count = |name: &str| value(name).map(|n| n.max(0.0) as u32);
    // Only matches between players have a standing: victory or defeat.
    let standing = text(&values["standing"]["basic"]["displayValue"]);
    let result = standing.map(str::to_owned).or_else(|| {
        let done = value("completed")? == 1.0 && value("completionReason").unwrap_or(0.0) == 0.0;
        Some(if done { COMPLETED } else { NOT_COMPLETED }.to_owned())
    });
    Outcome {
        duration: count("activityDurationSeconds").map(|s| Duration::from_secs(s.into())),
        result,
        kills: count("kills"),
        deaths: count("deaths"),
    }
}

/// An entry of an activity history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastRun {
    pub id: i64,
    pub activity: u32,
    pub started: Option<SystemTime>,
    pub outcome: Outcome,
}

pub fn past_runs(history: &Value) -> Vec<PastRun> {
    let read = |run: &Value| {
        let details = &run["activityDetails"];
        // The director's activity is the one the user chose.
        let activity = [&details["directorActivityHash"], &details["referenceId"]];
        Some(PastRun {
            id: int(&details["instanceId"])?,
            activity: activity.into_iter().filter_map(hash).find(|h| *h != 0)?,
            started: time(&run["period"]),
            outcome: outcome(&run["values"]),
        })
    };
    let runs = list(&history["activities"]);
    runs.iter().filter_map(read).collect()
}

/// The players of a run and how it went for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub players: Vec<RunPlayer>,
    pub own: Outcome,
}

/// `None` if there are no players in it.
pub fn players(report: &Value, user: i64) -> Option<Report> {
    let mut players: Vec<RunPlayer> = Vec::new();
    let mut own = Outcome::default();
    // A player who came back or changed the character is in it again.
    let mut known: HashMap<i64, usize> = HashMap::new();
    for entry in list(&report["entries"]) {
        let player = &entry["player"];
        let card = &player["destinyUserInfo"];
        let id = int(&card["membershipId"]);
        let outcome = outcome(&entry["values"]);
        let (kills, deaths) = (outcome.kills, outcome.deaths);
        if id == Some(user) {
            own.add(outcome);
        }
        if let Some(index) = id.and_then(|id| known.get(&id)) {
            let player = &mut players[*index];
            player.kills = sum(player.kills, kills);
            player.deaths = sum(player.deaths, deaths);
            continue;
        }
        let name = [&card["bungieGlobalDisplayName"], &card["displayName"]];
        let name = name.into_iter().find_map(text);
        if let Some(id) = id {
            known.insert(id, players.len());
        }
        players.push(RunPlayer {
            name: name.unwrap_or("Unknown player").to_owned(),
            class: text(&player["characterClass"]).unwrap_or("").to_owned(),
            kills,
            deaths,
        });
    }
    if let Some(index) = known.get(&user).copied() {
        // The user comes first.
        let player = players.remove(index);
        players.insert(0, player);
    }
    (!players.is_empty()).then_some(Report { players, own })
}
