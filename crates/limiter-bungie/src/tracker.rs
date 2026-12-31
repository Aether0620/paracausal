//! Decides what to ask Bungie, and when.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use limiter_model::{
    BungieActivity, BungieRun, BungieState, BungieStatus, HistoryState, RunReport, RunWeapon,
    Secret, MAX_RUNS,
};
use serde_json::Value;

use crate::api::{self, Failure, Host, Member, PastRun, Refusal, Report, Request, Transport};
use crate::Command;

/// How often to look at the current activity while Destiny runs.
const LIVE_GAP: Duration = Duration::from_secs(5);
/// A run that just ended can be missing in the history. Asks once more.
const LATE_RUN: Duration = Duration::from_secs(30);
/// Shortest time between two refreshes by the user.
const REFRESH_GAP: Duration = Duration::from_secs(5);
/// Longest wait after errors, unless Bungie asks for more.
const MAX_WAIT: Duration = Duration::from_secs(300);
/// Reports kept, so that none is asked for twice.
const MAX_REPORTS: usize = 100;

/// Shown for an activity that Bungie does not describe.
const UNKNOWN: &str = "Unknown activity";
/// Shown for a weapon whose name could not be looked up.
const UNKNOWN_WEAPON: &str = "Unknown weapon";
/// Names of weapons kept, so that none is asked for twice.
const MAX_WEAPONS: usize = 500;
/// How often to ask for the name of a weapon while Bungie cannot be reached.
const WEAPON_TRIES: u32 = 3;

#[derive(Debug, Clone, Copy)]
pub struct Now {
    /// For waiting.
    pub instant: Instant,
    /// For comparing with Bungie's times.
    pub time: SystemTime,
}

impl Now {
    /// Reads both clocks.
    pub fn read() -> Self {
        Self {
            instant: Instant::now(),
            time: SystemTime::now(),
        }
    }
}

enum Account {
    Unknown,
    /// Several accounts can have the name. The one played last counts.
    Choosing {
        left: Vec<Member>,
        best: Option<(SystemTime, Member, Vec<i64>)>,
    },
    Known {
        member: Member,
        characters: Vec<i64>,
    },
}

/// Reads the histories of all characters, one after another.
struct History {
    left: Vec<i64>,
    found: Vec<PastRun>,
    any: bool,
    /// Something has just ended and should be in it.
    expects_new: bool,
}

/// What to ask next.
enum Job {
    Search,
    Characters(Member),
    Live(Member),
    Name(u32),
    Weapon(u32),
    History(Member, i64),
    Report(Member, i64),
}

/// See the crate's documentation.
pub struct Tracker {
    transport: Box<dyn Transport>,
    key: Option<Secret>,
    name: String,
    playing: bool,
    /// Something is wanted even if Destiny does not run.
    asked: bool,
    /// Trying again is pointless until the user changes something.
    stopped: bool,
    blocked_until: Option<Instant>,
    /// The block comes from Bungie, so that a refresh cannot lift it.
    limited: bool,
    failures: u32,
    refreshed: Option<Instant>,
    wants_refresh: bool,

    account: Account,
    live_at: Option<Instant>,
    /// The activity now, 0 for none, and when it started.
    current: Option<(u32, Option<SystemTime>)>,
    history: Option<History>,
    /// Look for a late run then.
    late_at: Option<Instant>,

    /// `None` for activities that could not be looked up.
    names: HashMap<u32, Option<String>>,
    reports: HashMap<i64, Report>,
    /// Why there is no report.
    failed: HashMap<i64, String>,
    /// Where reports are, as far as known.
    reports_host: Host,
    /// The run the user looks at.
    open: Option<i64>,
    /// Its report still has to be asked for.
    wants_report: bool,
    /// The player in it whose weapons the user looks at.
    player: Option<usize>,
    /// `None` for weapons that could not be looked up.
    weapons: HashMap<u32, Option<String>>,
    /// How often the names of the opened player's weapons were asked for without
    /// an answer.
    tries: HashMap<u32, u32>,
    runs: Vec<PastRun>,
    state: BungieState,
}

impl Tracker {
    pub fn new(transport: Box<dyn Transport>) -> Self {
        Self {
            transport,
            key: None,
            name: String::new(),
            playing: false,
            asked: false,
            stopped: false,
            blocked_until: None,
            limited: false,
            failures: 0,
            refreshed: None,
            wants_refresh: false,
            account: Account::Unknown,
            live_at: None,
            current: None,
            history: None,
            late_at: None,
            names: HashMap::new(),
            reports: HashMap::new(),
            failed: HashMap::new(),
            reports_host: Host::Www,
            open: None,
            wants_report: false,
            player: None,
            weapons: HashMap::new(),
            tries: HashMap::new(),
            runs: Vec::new(),
            state: BungieState::default(),
        }
    }

    pub fn state(&self) -> &BungieState {
        &self.state
    }

    pub fn command(&mut self, command: Command) {
        match command {
            Command::Account { key, name } => {
                if key != self.key || name != self.name {
                    let transport = std::mem::replace(&mut self.transport, Box::new(Nowhere));
                    let names = std::mem::take(&mut self.names);
                    let weapons = std::mem::take(&mut self.weapons);
                    let reports_host = self.reports_host;
                    let playing = self.playing;
                    // Bungie asked this PC to wait, whoever it asks about.
                    let wait = self.blocked_until.filter(|_| self.limited);
                    *self = Self::new(transport);
                    if wait.is_some() {
                        self.blocked_until = wait;
                        self.limited = true;
                        self.state.status = BungieStatus::RateLimited;
                    }
                    self.key = key;
                    self.name = name;
                    self.playing = playing;
                    // Names are the same for everyone.
                    self.names = names;
                    self.weapons = weapons;
                    self.reports_host = reports_host;
                }
            }
            Command::Playing(playing) => {
                if self.playing && !playing {
                    self.ended();
                    self.current = None;
                    self.state.activity = BungieActivity::Unknown;
                    self.state.fireteam = None;
                    self.state.updated = None;
                }
                self.playing = playing;
                self.live_at = None;
            }
            Command::Refresh => self.wants_refresh = true,
            Command::OpenRun(run) => self.open_run(run),
            Command::OpenPlayer(player) => self.open_player(player),
        }
    }

    fn open_run(&mut self, run: Option<i64>) {
        let before = self.open;
        self.open = run.filter(|id| self.runs.iter().any(|run| run.id == *id));
        if self.open != before {
            self.open_player(Some(0));
        }
        // One without the detailed counts may have them by now.
        let have = |id| self.reports.get(id).is_some_and(|r| r.complete);
        self.wants_report = self.open.as_ref().is_some_and(|id| !have(id));
        if let Some(id) = self.open.filter(|_| self.wants_report) {
            if self.stopped {
                self.failed.insert(id, self.state.status.help().to_owned());
                self.wants_report = false;
            } else {
                self.failed.remove(&id);
                self.asked = true;
                // The user need not wait for our own pause after an error.
                if !self.limited {
                    self.blocked_until = None;
                }
            }
        }
        self.show();
    }

    /// Weapons of a player who was open before are no longer asked for.
    fn open_player(&mut self, player: Option<usize>) {
        self.player = player;
        self.tries.clear();
        // Also while Destiny is closed.
        self.asked |= self.unnamed_weapon().is_some();
        self.show();
    }

    /// The weapons of the player the user looks at.
    fn open_weapons(&self) -> &[RunWeapon] {
        let report = self.open.and_then(|id| self.reports.get(&id));
        let player = report.zip(self.player);
        player
            .and_then(|(report, index)| report.details.players.get(index))
            .map_or(&[], |player| &player.weapons)
    }

    /// The next one to ask for. One that got no answer waits for the others.
    fn unnamed_weapon(&self) -> Option<u32> {
        let unnamed = self.open_weapons().iter().map(|weapon| weapon.hash);
        unnamed
            .filter(|hash| !self.weapons.contains_key(hash))
            .min_by_key(|hash| self.tries.get(hash).copied().unwrap_or(0))
    }

    fn name_weapon(&mut self, hash: u32, name: Option<String>) {
        if self.weapons.len() >= MAX_WEAPONS {
            // Those being looked at stay, or they would be asked for again.
            let open: HashSet<u32> = self.open_weapons().iter().map(|w| w.hash).collect();
            self.weapons.retain(|hash, _| open.contains(hash));
        }
        self.tries.remove(&hash);
        self.weapons.insert(hash, name);
    }

    /// Asks at most one question. Returns when to call this again, or `None` if
    /// only a command can change something.
    pub fn step(&mut self, now: Now) -> Option<Instant> {
        if self.key.is_none() {
            self.state.status = BungieStatus::NoKey;
            return None;
        }
        if api::parse_name(&self.name).is_none() {
            self.state.status = if self.name.trim().is_empty() {
                BungieStatus::NoName
            } else {
                BungieStatus::BadName
            };
            return None;
        }
        if std::mem::take(&mut self.wants_refresh) {
            self.refresh(now);
        }
        if self.stopped {
            return None;
        }
        if !self.playing && !self.asked {
            if matches!(self.account, Account::Unknown) {
                self.state.status = BungieStatus::Waiting;
            }
            return None;
        }
        if let Some(until) = self.blocked_until {
            if now.instant < until {
                return Some(until);
            }
            self.blocked_until = None;
            self.limited = false;
        }
        if self.late_at.is_some_and(|at| now.instant >= at) {
            self.late_at = None;
            self.start_history(false);
        }
        if let Some(job) = self.next_job(now) {
            self.run(job, now);
            self.show();
            if self.stopped {
                return None;
            }
            return Some(self.blocked_until.unwrap_or(now.instant));
        }
        self.asked = self.late_at.is_some();
        let live_at = self.live_at.filter(|_| self.playing);
        live_at.into_iter().chain(self.late_at).min()
    }

    fn refresh(&mut self, now: Now) {
        let recent = |at: Instant| now.instant.saturating_duration_since(at) < REFRESH_GAP;
        if self.refreshed.is_some_and(recent) {
            return;
        }
        self.refreshed = Some(now.instant);
        self.asked = true;
        self.stopped = false;
        if !self.limited {
            self.blocked_until = None;
        }
        self.live_at = None;
        self.late_at = None;
        // Those that failed.
        self.names.retain(|_, name| name.is_some());
        self.weapons.retain(|_, name| name.is_some());
        self.tries.clear();
        self.start_history(false);
    }

    /// The current activity is over, if there was one.
    fn ended(&mut self) {
        let Some((hash, _)) = self.current else {
            return;
        };
        if self.is_real(hash) {
            self.asked = true;
            self.start_history(true);
        }
    }

    /// Whether this is an activity, and not orbit.
    fn is_real(&self, hash: u32) -> bool {
        hash != 0 && self.names.get(&hash) != Some(&Some(String::new()))
    }

    fn start_history(&mut self, expects_new: bool) {
        if let Account::Known { characters, .. } = &self.account {
            if self.state.history != HistoryState::Ready {
                self.state.history = HistoryState::Loading;
            }
            self.history = Some(History {
                left: characters.clone(),
                found: Vec::new(),
                any: false,
                expects_new,
            });
        }
    }

    fn next_job(&mut self, now: Now) -> Option<Job> {
        let member = match &self.account {
            Account::Unknown => return Some(Job::Search),
            Account::Choosing { left, .. } => {
                return left.first().cloned().map(Job::Characters);
            }
            Account::Known { member, .. } => member.clone(),
        };
        if self.playing && self.live_at.is_none_or(|at| now.instant >= at) {
            return Some(Job::Live(member));
        }
        // The user is looking at it, so it comes first.
        if let Some(id) = self.open.filter(|_| self.wants_report) {
            return Some(Job::Report(member, id));
        }
        let current = self.current.map(|(hash, _)| hash);
        let unnamed = |hash: &u32| *hash != 0 && !self.names.contains_key(hash);
        if let Some(hash) = current.filter(unnamed) {
            return Some(Job::Name(hash));
        }
        if let Some(hash) = self.unnamed_weapon() {
            return Some(Job::Weapon(hash));
        }
        if let Some(character) = self.history.as_ref().and_then(|h| h.left.first()) {
            return Some(Job::History(member, *character));
        }
        for run in &self.runs {
            if unnamed(&run.activity) {
                return Some(Job::Name(run.activity));
            }
        }
        None
    }

    fn run(&mut self, job: Job, now: Now) {
        if matches!(self.account, Account::Unknown) {
            self.state.status = BungieStatus::Loading;
        }
        let request = match &job {
            Job::Search => {
                let Some((name, code)) = api::parse_name(&self.name) else {
                    return;
                };
                api::search(name, code)
            }
            // Profiles
            Job::Characters(member) => api::profile(member, "100"),
            // CharacterActivities and Transitory
            Job::Live(member) => api::profile(member, "204,1000"),
            Job::Name(hash) => api::activity(*hash),
            Job::Weapon(hash) => api::item(*hash),
            Job::History(member, character) => api::history(member, *character, MAX_RUNS),
            Job::Report(_, id) => api::report(*id, self.reports_host),
        };
        let answer = self.ask(&request, now);
        let refusal = answer.as_ref().err().copied();
        let result = answer.map_err(|refusal| refusal.failure);
        // These stop everything, whatever was asked. The rest depends. Problems of
        // the host for reports say nothing about the other one, except that Bungie
        // wants us to wait.
        let everything = |failure| match failure {
            Failure::RateLimited => true,
            Failure::WrongKey | Failure::Maintenance | Failure::Offline => {
                request.host == Host::Www
            }
            _ => false,
        };
        if let Some(failure) = result.as_ref().err().copied().filter(|f| everything(*f)) {
            self.fail(failure, now);
            if let Job::Report(_, id) = job {
                // It is asked for again after the wait, while it is open.
                self.failed.insert(id, self.state.status.help().to_owned());
            }
            if let Job::Weapon(hash) = job {
                let tries = self.tries.entry(hash).or_default();
                *tries += 1;
                if *tries >= WEAPON_TRIES {
                    self.name_weapon(hash, None);
                }
            }
            return;
        }
        match job {
            Job::Search => match result.map(|found| api::members(&found)) {
                Ok(members) if members.is_empty() => self.fail(Failure::NotFound, now),
                Ok(left) => self.account = Account::Choosing { left, best: None },
                Err(failure) => self.fail(failure, now),
            },
            Job::Characters(member) => {
                let characters = result.ok().as_ref().and_then(api::characters);
                self.choose(member, characters, now);
            }
            Job::Live(_) => match result {
                Ok(profile) => self.live(&profile, now),
                Err(failure) => return self.fail(failure, now),
            },
            Job::Name(hash) => {
                let name = result
                    .ok()
                    .map(|definition| api::activity_name(&definition));
                self.names.insert(hash, name);
            }
            Job::Weapon(hash) => {
                let name = result.ok().as_ref().and_then(api::item_name);
                self.name_weapon(hash, name);
            }
            Job::History(..) => self.read_history(result.ok(), now),
            // Asked for again with the next step, at a place that is fixed here and
            // not taken from the answer.
            Job::Report(..)
                if request.host == Host::Www && matches!(result, Err(Failure::Moved)) =>
            {
                self.reports_host = Host::Stats;
            }
            Job::Report(member, id) => {
                self.wants_report = false;
                let report = result.ok().and_then(|r| api::players(&r, member.id));
                match report {
                    Some(report) => {
                        self.failed.remove(&id);
                        if self.reports.len() >= MAX_REPORTS {
                            let shown: HashSet<i64> = self.runs.iter().map(|r| r.id).collect();
                            self.reports.retain(|id, _| shown.contains(id));
                        }
                        self.reports.insert(id, report);
                    }
                    None => {
                        self.failed.insert(id, why_no_report(refusal));
                    }
                }
            }
        }
        if matches!(self.account, Account::Known { .. }) && self.failures == 0 {
            self.state.status = BungieStatus::Ready;
        }
    }

    fn ask(&mut self, request: &Request, now: Now) -> Result<Value, Refusal> {
        let Some(key) = &self.key else {
            return Err(Refusal {
                failure: Failure::WrongKey,
                status: None,
                code: None,
            });
        };
        let asked = Instant::now();
        let (result, wait) = api::unwrap(self.transport.send(request, key));
        if !wait.is_zero() {
            // From when the answer came, which can be seconds later.
            self.blocked_until = Some(now.instant + asked.elapsed() + wait);
            self.limited = true;
        }
        if result.is_ok() {
            self.failures = 0;
        }
        result
    }

    /// Shows what is wrong, and waits longer each time.
    fn fail(&mut self, failure: Failure, now: Now) {
        self.failures = self.failures.saturating_add(1);
        let (status, wait) = match failure {
            Failure::WrongKey => (BungieStatus::WrongKey, None),
            Failure::NotFound => (BungieStatus::NameNotFound, None),
            Failure::Private => (BungieStatus::Private, Some(MAX_WAIT)),
            Failure::RateLimited => (BungieStatus::RateLimited, Some(self.backoff(30))),
            Failure::Maintenance => (BungieStatus::Maintenance, Some(self.backoff(60))),
            Failure::Offline => (BungieStatus::Offline, Some(self.backoff(10))),
            Failure::Moved | Failure::NoReport | Failure::Unexpected => {
                (BungieStatus::Failed, Some(self.backoff(10)))
            }
        };
        self.state.status = status;
        self.limited |= failure == Failure::RateLimited;
        match wait {
            // Bungie may have asked for more already.
            Some(wait) => self.blocked_until = self.blocked_until.max(Some(now.instant + wait)),
            None => self.stopped = true,
        }
    }

    fn backoff(&self, seconds: u64) -> Duration {
        let doubled = self.failures.saturating_sub(1).min(8);
        Duration::from_secs(seconds << doubled).min(MAX_WAIT)
    }

    fn choose(&mut self, member: Member, found: Option<(SystemTime, Vec<i64>)>, now: Now) {
        let Account::Choosing { left, best } = &mut self.account else {
            return;
        };
        left.retain(|other| *other != member);
        if let Some((played, characters)) = found {
            if best.as_ref().is_none_or(|(before, ..)| played > *before) {
                *best = Some((played, member, characters));
            }
        }
        if !left.is_empty() {
            return;
        }
        match best.take() {
            Some((_, member, characters)) => {
                self.account = Account::Known { member, characters };
                self.start_history(false);
            }
            None => {
                self.account = Account::Unknown;
                self.fail(Failure::Private, now);
            }
        }
    }

    fn live(&mut self, profile: &Value, now: Now) {
        self.live_at = Some(now.instant + LIVE_GAP);
        let live = api::live(profile);
        // Not the time of this PC instead: the data can be older than that.
        self.state.updated = live.updated;
        self.state.fireteam = live.fireteam;
        if live.activity.is_none() {
            // Hidden. That does not change from one moment to the next.
            self.live_at = Some(now.instant + 12 * LIVE_GAP);
            self.state.activity = BungieActivity::Unavailable;
        }
        if self.current.is_some() && self.current != live.activity && live.activity.is_some() {
            self.ended();
        }
        self.current = live.activity;
    }

    fn read_history(&mut self, answer: Option<Value>, now: Now) {
        let Some(history) = &mut self.history else {
            return;
        };
        history.left.remove(0);
        if let Some(answer) = answer {
            history.any = true;
            history.found.extend(api::past_runs(&answer));
        }
        if !history.left.is_empty() {
            return;
        }
        let Some(History {
            mut found,
            any,
            expects_new,
            ..
        }) = self.history.take()
        else {
            return;
        };
        if !any {
            self.state.history = HistoryState::Unavailable;
            return;
        }
        found.sort_by_key(|run| std::cmp::Reverse((run.started, run.id)));
        // The user can have been in a run with several characters.
        found.dedup_by(|again, run| {
            let same = again.id == run.id;
            if same {
                run.outcome.add(std::mem::take(&mut again.outcome));
            }
            same
        });
        let newest = |runs: &[PastRun]| runs.first().map(|run| run.id);
        if expects_new && newest(&found) == newest(&self.runs) {
            self.late_at = Some(now.instant + LATE_RUN);
        }
        // The one being looked at stays, even if it is too old now or its
        // character's history did not come.
        let open = self.open.and_then(|open| {
            let position = found.iter().position(|run| run.id == open);
            let missing = position.is_none_or(|position| position >= MAX_RUNS);
            let mut all = found.iter().chain(&self.runs);
            all.find(|run| missing && run.id == open).cloned()
        });
        found.truncate(MAX_RUNS);
        if let Some(open) = open {
            found.push(open);
            found.sort_by_key(|run| std::cmp::Reverse((run.started, run.id)));
        }
        self.runs = found;
        let runs = &self.runs;
        self.failed
            .retain(|id, _| runs.iter().any(|run| run.id == *id));
        self.state.history = HistoryState::Ready;
    }

    /// Puts together what is known for the user.
    fn show(&mut self) {
        let name = |hash: u32| match self.names.get(&hash) {
            None => None,
            Some(Some(name)) if !name.is_empty() => Some(name.clone()),
            Some(_) => Some(UNKNOWN.to_owned()),
        };
        if let Some((hash, started)) = self.current {
            self.state.activity = if self.is_real(hash) {
                BungieActivity::In {
                    name: name(hash),
                    started,
                }
            } else {
                BungieActivity::None
            };
        }
        let details = |report: &Report| {
            let mut details = report.details.clone();
            let players = details.players.iter_mut();
            for weapon in players.flat_map(|player| &mut player.weapons) {
                let unknown = || UNKNOWN_WEAPON.to_owned();
                weapon.name = match self.weapons.get(&weapon.hash) {
                    Some(name) => Some(name.clone().unwrap_or_else(unknown)),
                    // Nothing is asked any more.
                    None => self.stopped.then(unknown),
                };
            }
            details
        };
        let show_run = |run: &PastRun| {
            let report = self.reports.get(&run.id);
            let own = report.map(|r| &r.own);
            let history = &run.outcome;
            // The report is the final word, where it says something.
            BungieRun {
                id: run.id,
                name: name(run.activity),
                started: run.started,
                duration: own.and_then(|o| o.duration).or(history.duration),
                result: own
                    .and_then(|o| o.result.clone())
                    .or_else(|| history.result.clone()),
                // The history first: opening a run must not hide it.
                completed: history.completed.or(own.and_then(|o| o.completed)),
                kills: own.and_then(|o| o.kills).or(history.kills),
                deaths: own.and_then(|o| o.deaths).or(history.deaths),
                report: match report {
                    Some(report) => RunReport::Ready(details(report).into()),
                    None => match self.failed.get(&run.id) {
                        Some(why) => RunReport::Failed(why.clone()),
                        None if self.wants_report && self.open == Some(run.id) => {
                            RunReport::Loading
                        }
                        None => RunReport::NotAsked,
                    },
                },
            }
        };
        self.state.runs = self.runs.iter().map(show_run).collect();
    }
}

/// What to tell the user, without claiming more than is known. `None` if there was
/// a report, but not one that can be read.
fn why_no_report(refusal: Option<Refusal>) -> String {
    let Some(refusal) = refusal else {
        return "Limiter could not read Bungie's report.".to_owned();
    };
    let numbers = refusal.numbers();
    let status = match refusal.failure {
        Failure::NoReport => return "Bungie has no report for this run.".to_owned(),
        Failure::Private => return "The report is private.".to_owned(),
        Failure::Moved => {
            return format!(
                "Bungie points to another address ({numbers}). Limiter does not follow."
            );
        }
        Failure::NotFound | Failure::Unexpected => {
            return format!("Bungie answered with an error ({numbers}).");
        }
        Failure::WrongKey => BungieStatus::WrongKey,
        Failure::RateLimited => BungieStatus::RateLimited,
        Failure::Maintenance => BungieStatus::Maintenance,
        Failure::Offline => BungieStatus::Offline,
    };
    status.help().to_owned()
}

/// Stands in while the real transport is moved.
struct Nowhere;

impl Transport for Nowhere {
    fn send(&mut self, _: &Request, _: &Secret) -> Result<api::Response, api::Unreachable> {
        Err(api::Unreachable)
    }
}
