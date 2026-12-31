//! Decides what to ask Bungie, and when.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use limiter_model::{
    BungieActivity, BungieRun, BungieState, BungieStatus, HistoryState, RunReport, Secret,
    RUNS_SHOWN,
};
use serde_json::Value;

use crate::api::{self, Failure, Member, PastRun, Report, Request, Transport};
use crate::Command;

/// How often to look at the current activity while Destiny runs.
const LIVE_GAP: Duration = Duration::from_secs(5);
/// Runs asked for per character, so that there are some completed ones.
const RUNS: usize = 50;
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
    failed: HashMap<i64, &'static str>,
    /// The run the user looks at.
    open: Option<i64>,
    /// Its report still has to be asked for.
    wants_report: bool,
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
            open: None,
            wants_report: false,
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
                    // Names of activities are the same for everyone.
                    self.names = names;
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
        }
    }

    fn open_run(&mut self, run: Option<i64>) {
        self.open = run.filter(|id| self.runs.iter().any(|run| run.id == *id));
        // One without the detailed counts may have them by now.
        let have = |id| self.reports.get(id).is_some_and(|r| r.complete);
        self.wants_report = self.open.as_ref().is_some_and(|id| !have(id));
        if let Some(id) = self.open.filter(|_| self.wants_report) {
            if self.stopped {
                self.failed.insert(id, self.state.status.help());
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
            Job::History(member, character) => api::history(member, *character, RUNS),
            Job::Report(_, id) => api::report(*id),
        };
        let result = self.ask(&request, now);
        // These stop everything, whatever was asked. The rest depends.
        if let Err(
            failure @ (Failure::WrongKey
            | Failure::RateLimited
            | Failure::Maintenance
            | Failure::Offline),
        ) = result
        {
            self.fail(failure, now);
            if let Job::Report(_, id) = job {
                // It is asked for again after the wait, while it is open.
                self.failed.insert(id, self.state.status.help());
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
            Job::History(..) => self.read_history(result.ok(), now),
            Job::Report(member, id) => {
                self.wants_report = false;
                let report = result
                    .and_then(|report| api::players(&report, member.id).ok_or(Failure::NotFound));
                match report {
                    Ok(report) => {
                        self.failed.remove(&id);
                        if self.reports.len() >= MAX_REPORTS {
                            let shown: HashSet<i64> = self.runs.iter().map(|r| r.id).collect();
                            self.reports.retain(|id, _| shown.contains(id));
                        }
                        self.reports.insert(id, report);
                    }
                    Err(failure) => {
                        let why = match failure {
                            Failure::NotFound => "Bungie has no report for this run yet.",
                            Failure::Private => "The report is private.",
                            Failure::Moved => {
                                "Bungie has moved its reports to another address. Limiter only \
                                 connects to www.bungie.net."
                            }
                            _ => "Bungie answered with an error.",
                        };
                        self.failed.insert(id, why);
                    }
                }
            }
        }
        if matches!(self.account, Account::Known { .. }) && self.failures == 0 {
            self.state.status = BungieStatus::Ready;
        }
    }

    fn ask(&mut self, request: &Request, now: Now) -> Result<Value, Failure> {
        let Some(key) = &self.key else {
            return Err(Failure::WrongKey);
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
            Failure::Moved | Failure::Unexpected => (BungieStatus::Failed, Some(self.backoff(10))),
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
        // The last ones, the last completed ones, and the one being looked at.
        let (mut all, mut completed) = (0, 0);
        found.retain(|run| {
            let done = run.outcome.completed == Some(true);
            all += 1;
            completed += usize::from(done);
            all <= RUNS_SHOWN || (done && completed <= RUNS_SHOWN) || self.open == Some(run.id)
        });
        let newest = |runs: &[PastRun]| runs.first().map(|run| run.id);
        if expects_new && newest(&found) == newest(&self.runs) {
            self.late_at = Some(now.instant + LATE_RUN);
        }
        self.runs = found;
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
                    Some(report) => RunReport::Ready(report.details.clone().into()),
                    None => match self.failed.get(&run.id) {
                        Some(why) => RunReport::Failed(why),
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

/// Stands in while the real transport is moved.
struct Nowhere;

impl Transport for Nowhere {
    fn send(&mut self, _: &Request, _: &Secret) -> Result<api::Response, api::Unreachable> {
        Err(api::Unreachable)
    }
}
