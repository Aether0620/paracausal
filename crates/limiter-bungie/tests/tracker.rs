//! The tracker with hand-made answers. Nothing here uses the network.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use limiter_bungie::{
    parse_key, parse_name, Command, Host, Method, Now, Request, Response, Tracker, Transport,
    Unreachable, Worker,
};
use limiter_model::{
    BungieActivity, BungieRun, BungieState, BungieStatus, HistoryState, RunDetails, RunPlayer,
    RunReport, RunWeapon, Secret, MAX_RUNS,
};
use serde_json::{json, Value};

const KEY: &str = "0123456789abcdef0123456789abcdef";

type Answer = Result<Response, Unreachable>;

#[derive(Default)]
struct Bungie {
    /// Newest rule first: part of a path and what to answer.
    rules: Vec<(&'static str, Answer)>,
    /// What the second host answers.
    stats: Option<Answer>,
    asked: Vec<Request>,
    keys: Vec<String>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Bungie>>);

impl Transport for Fake {
    fn send(&mut self, request: &Request, key: &Secret) -> Answer {
        let mut bungie = self.0.lock().unwrap();
        bungie.asked.push(request.clone());
        bungie.keys.push(key.expose().to_owned());
        if request.host == Host::Stats {
            assert!(request.path.contains("/PostGameCarnageReport/"));
            return bungie.stats.clone().expect("nothing goes there yet");
        }
        let rule = bungie.rules.iter().find(|(p, _)| request.path.contains(p));
        rule.map_or_else(|| error(500, 1618, 0), |(_, answer)| answer.clone())
    }
}

fn ok(response: Value) -> Answer {
    let body = json!({ "Response": response, "ErrorCode": 1, "ThrottleSeconds": 0 });
    Ok(Response {
        status: 200,
        body: body.to_string().into_bytes(),
    })
}

fn error(status: u16, code: i64, throttle: u64) -> Answer {
    let body = json!({ "ErrorCode": code, "ThrottleSeconds": throttle, "Message": "SECRET" });
    Ok(Response {
        status,
        body: body.to_string().into_bytes(),
    })
}

fn stat(value: f64) -> Value {
    json!({ "basic": { "value": value, "displayValue": value.to_string() } })
}

fn past(id: i64, activity: u32, period: &str, completed: f64) -> Value {
    json!({
        "period": period,
        "activityDetails": { "instanceId": id.to_string(), "referenceId": activity },
        "values": {
            "completed": stat(completed), "completionReason": stat(0.0),
            "activityDurationSeconds": stat(600.0), "kills": stat(3.0), "deaths": stat(1.0),
        },
    })
}

fn live(hash: u32, started: &str) -> Answer {
    ok(json!({
        "responseMintedTimestamp": "2026-12-31T08:00:00Z",
        "secondaryComponentsMintedTimestamp": "2026-12-31T07:59:50.123Z",
        "characterActivities": { "privacy": 1, "data": {
            "11": { "dateActivityStarted": "2026-12-30T00:00:00Z", "currentActivityHash": 9 },
            "12": { "dateActivityStarted": started, "currentActivityHash": hash },
        }},
        "profileTransitoryData": { "data": { "partyMembers": [
            { "membershipId": "77", "displayName": "Me" },
            { "membershipId": "78", "displayName": "Friend" },
        ]}},
    }))
}

fn name(name: &str) -> Answer {
    ok(json!({ "originalDisplayProperties": { "name": name } }))
}

struct Test {
    tracker: Tracker,
    bungie: Fake,
    now: Instant,
}

impl Test {
    /// Bungie works, the user is in activity 500, and Destiny runs.
    fn new() -> Self {
        let bungie = Fake::default();
        bungie.0.lock().unwrap().rules = vec![
            (
                "/SearchDestinyPlayerByBungieName/",
                ok(json!([{ "membershipType": 3, "membershipId": "77" }])),
            ),
            (
                "components=100",
                ok(json!({ "profile": { "data": {
                    "characterIds": ["11", "12"], "dateLastPlayed": "2026-12-31T07:00:00Z",
                }}})),
            ),
            ("components=204", live(500, "2026-12-31T07:30:38Z")),
            ("DestinyActivityDefinition/500/", name("Last Wish")),
            ("DestinyActivityDefinition/600/", name("Control")),
            ("DestinyActivityDefinition/1/", name("")),
            (
                "Character/11/",
                ok(json!({ "activities": [past(1, 500, "2026-12-30T10:00:00Z", 1.0)] })),
            ),
            (
                "Character/12/",
                ok(json!({ "activities": [
                    past(3, 600, "2026-12-31T06:00:00Z", 0.0),
                    past(2, 500, "2026-12-30T12:00:00Z", 1.0),
                ]})),
            ),
            (
                "PostGameCarnageReport/",
                ok(json!({ "entries": [
                    { "player": { "destinyUserInfo": {
                        "membershipId": "78", "bungieGlobalDisplayName": "Friend" },
                        "characterClass": "Titan" },
                      "values": { "kills": stat(20.0), "deaths": stat(2.0) },
                      "extended": { "values": { "precisionKills": stat(9.0) } } },
                    { "player": { "destinyUserInfo": {
                        "membershipId": "77", "displayName": "Me" } },
                      "values": { "kills": stat(5.0), "deaths": stat(1.0),
                        "activityDurationSeconds": stat(1234.0) } },
                    { "player": { "destinyUserInfo": { "membershipId": "77" } },
                      "values": { "kills": stat(2.0), "deaths": stat(4.0) } },
                ]})),
            ),
        ];
        let mut test = Self {
            tracker: Tracker::new(Box::new(bungie.clone())),
            bungie,
            now: Instant::now(),
        };
        test.tracker.command(Command::Playing(true));
        test.account(Some(KEY), "Me#0042");
        test
    }

    fn account(&mut self, key: Option<&str>, name: &str) {
        self.tracker.command(Command::Account {
            key: key.map(Secret::new),
            name: name.into(),
        });
    }

    fn rule(&self, path: &'static str, answer: Answer) {
        self.bungie
            .0
            .lock()
            .unwrap()
            .rules
            .insert(0, (path, answer));
    }

    /// Takes the last rule back.
    fn unrule(&self) {
        drop(self.bungie.0.lock().unwrap().rules.remove(0));
    }

    fn step(&mut self) -> Option<Instant> {
        self.tracker.step(Now {
            instant: self.now,
            time: SystemTime::now(),
        })
    }

    /// Does everything that is due within this time.
    fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        while let Some(due) = self.step().filter(|due| *due <= end) {
            self.now = self.now.max(due);
        }
        self.now = end;
    }

    /// The paths asked for since the last call.
    fn asked(&self) -> Vec<String> {
        let asked = std::mem::take(&mut self.bungie.0.lock().unwrap().asked);
        asked.into_iter().map(|request| request.path).collect()
    }

    fn state(&self) -> &BungieState {
        self.tracker.state()
    }

    /// The user opens a run.
    fn open(&mut self, id: i64) {
        self.tracker.command(Command::OpenRun(Some(id)));
        self.wait(Duration::from_millis(100));
    }

    fn run(&self, id: i64) -> &BungieRun {
        self.state().runs.iter().find(|run| run.id == id).unwrap()
    }
}

fn details(run: &BungieRun) -> &RunDetails {
    let RunReport::Ready(details) = &run.report else {
        panic!("no players: {:?}", run.report);
    };
    details
}

fn at(text: &str) -> SystemTime {
    // Seconds since 1970 for the times used here.
    let seconds = match text {
        "2026-12-31T07:30:38Z" => 1_798_702_238,
        "2026-12-31T07:59:50Z" => 1_798_703_990,
        _ => panic!("add {text}"),
    };
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn without_a_key_or_name_nothing_is_asked() {
    for (key, name, status) in [
        (None, "Me#0042", BungieStatus::NoKey),
        (Some(KEY), "", BungieStatus::NoName),
        (Some(KEY), "Me", BungieStatus::BadName),
    ] {
        let mut test = Test::new();
        test.account(key, name);
        test.wait(Duration::from_secs(3600));
        test.tracker.command(Command::Refresh);
        test.tracker.command(Command::Playing(false));
        test.tracker.command(Command::Playing(true));
        test.wait(Duration::from_secs(3600));
        assert_eq!(test.asked(), Vec::<String>::new());
        assert_eq!(test.state().status, status);
    }
}

#[test]
fn everything_is_looked_up_once() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    {
        let bungie = test.bungie.0.lock().unwrap();
        assert_eq!(bungie.asked[0].method, Method::Post);
        let body: Value = serde_json::from_str(bungie.asked[0].body.as_ref().unwrap()).unwrap();
        assert_eq!(body, json!({ "displayName": "Me", "displayNameCode": 42 }));
        assert!(bungie.asked[1..].iter().all(|r| r.method == Method::Get));
        assert!(bungie.keys.iter().all(|key| key == KEY));
    }
    let base = "/Platform/Destiny2";
    assert_eq!(
        test.asked(),
        [
            format!("{base}/SearchDestinyPlayerByBungieName/All/"),
            format!("{base}/3/Profile/77/?components=100"),
            format!("{base}/3/Profile/77/?components=204,1000"),
            format!("{base}/Manifest/DestinyActivityDefinition/500/"),
            format!("{base}/3/Account/77/Character/11/Stats/Activities/?count=50&page=0"),
            format!("{base}/3/Account/77/Character/12/Stats/Activities/?count=50&page=0"),
            format!("{base}/Manifest/DestinyActivityDefinition/600/"),
        ],
        "and no report, since no run was opened"
    );
    let state = test.state();
    assert_eq!(state.status, BungieStatus::Ready);
    assert_eq!(
        state.activity,
        BungieActivity::In {
            name: Some("Last Wish".into()),
            started: Some(at("2026-12-31T07:30:38Z")),
        }
    );
    assert_eq!(state.fireteam, Some(vec!["Me".into(), "Friend".into()]));
    assert_eq!(state.updated, Some(at("2026-12-31T07:59:50Z")));
    let shown: Vec<_> = state
        .runs
        .iter()
        .map(|r| (r.id, r.name.as_deref()))
        .collect();
    let expected = [(3, "Control"), (2, "Last Wish"), (1, "Last Wish")];
    assert_eq!(shown, expected.map(|(id, name)| (id, Some(name))));
    assert_eq!(state.runs[0].result.as_deref(), Some("Not completed"));
    assert_eq!(state.runs[1].result.as_deref(), Some("Completed"));
    assert!(state.runs.iter().all(|r| r.report == RunReport::NotAsked));
    assert_eq!(state.runs[0].duration, Some(Duration::from_secs(600)));

    // From the report, with both parts of the user's run.
    test.open(3);
    assert_eq!(
        test.asked(),
        [format!("{base}/Stats/PostGameCarnageReport/3/")]
    );
    let run = test.run(3);
    assert_eq!(run.duration, Some(Duration::from_secs(1234)));
    assert_eq!((run.kills, run.deaths), (Some(7), Some(5)));
    let players = details(run).players.iter();
    let players: Vec<_> = players.map(|p| (p.name.as_str(), p.kills)).collect();
    assert_eq!(players, [("Me", Some(7)), ("Friend", Some(20))]);
    assert_eq!(test.run(2).report, RunReport::NotAsked);

    // From now on only the live data, every 5 seconds.
    test.wait(Duration::from_secs(60));
    let asked = test.asked();
    assert_eq!(asked.len(), 12, "{asked:?}");
    assert!(asked
        .iter()
        .all(|path| path.contains("components=204,1000")));
}

#[test]
fn the_history_follows_the_end_of_an_activity() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    test.asked();
    // Back to orbit, which has a hash but no name.
    test.rule("components=204", live(1, "2026-12-31T08:10:00Z"));
    test.wait(Duration::from_secs(6));
    assert_eq!(test.state().activity, BungieActivity::None);
    let histories = |asked: &[String]| asked.iter().filter(|p| p.contains("/Stats/Act")).count();
    assert_eq!(histories(&test.asked()), 2, "one for each character");
    // The run was not in it yet, so it looks once more, and then no more.
    let late = json!({ "activities": [past(4, 500, "2026-12-31T07:30:38Z", 1.0)] });
    test.rule("Character/12/", ok(late));
    test.wait(Duration::from_secs(40));
    let asked = test.asked();
    assert_eq!(histories(&asked), 2);
    // No report, and no name again.
    assert!(!asked.iter().any(|p| p.contains("CarnageReport")));
    assert!(!asked.iter().any(|p| p.contains("Definition")), "{asked:?}");
    assert_eq!(test.state().runs[0].id, 4);
    test.wait(Duration::from_secs(300));
    assert_eq!(histories(&test.asked()), 0);
}

#[test]
fn nothing_is_polled_while_destiny_is_closed() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    test.asked();
    test.tracker.command(Command::Playing(false));
    test.wait(Duration::from_secs(3600));
    let asked = test.asked();
    assert!(!asked.iter().any(|p| p.contains("components")), "{asked:?}");
    assert_eq!(asked.len(), 4, "the history, and once more: {asked:?}");
    assert_eq!(test.state().activity, BungieActivity::Unknown);
    assert_eq!(test.state().fireteam, None);

    // Never started, only the button works, and not many times in a row.
    let mut test = Test::new();
    test.tracker.command(Command::Playing(false));
    test.wait(Duration::from_secs(3600));
    assert!(test.asked().is_empty());
    assert_eq!(test.state().status, BungieStatus::Waiting);
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(1));
    assert_eq!(test.asked().len(), 6);
    assert_eq!(test.state().status, BungieStatus::Ready);
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(1));
    assert!(test.asked().is_empty());
}

#[test]
fn a_wrong_key_or_name_stops_until_something_changes() {
    let cases = [
        (error(401, 2101, 0), BungieStatus::WrongKey),
        (error(500, 2102, 0), BungieStatus::WrongKey),
        (ok(json!([])), BungieStatus::NameNotFound),
        (error(404, 1601, 0), BungieStatus::NameNotFound),
    ];
    for (answer, status) in cases {
        let mut test = Test::new();
        test.rule("/Search", answer);
        test.wait(Duration::from_secs(3600));
        assert_eq!(test.state().status, status);
        assert_eq!(test.asked().len(), 1);
        test.unrule();
        test.account(Some(&KEY.replace('0', "f")), "Me#0042");
        test.wait(Duration::from_secs(1));
        assert_eq!(test.state().status, BungieStatus::Ready);
    }
}

#[test]
fn errors_are_shown_and_waited_out_longer_each_time() {
    let page = |status, body: &str| {
        Ok(Response {
            status,
            body: body.into(),
        })
    };
    let cases = [
        (Err(Unreachable), BungieStatus::Offline),
        (error(503, 5, 0), BungieStatus::Maintenance),
        (page(503, "<html>"), BungieStatus::Maintenance),
        (page(302, ""), BungieStatus::Failed),
        (error(500, 1626, 0), BungieStatus::Failed),
        (error(200, 36, 0), BungieStatus::RateLimited),
        (page(429, ""), BungieStatus::RateLimited),
        (ok(Value::Null), BungieStatus::Ready),
    ];
    for (answer, status) in cases {
        let mut test = Test::new();
        test.wait(Duration::from_secs(1));
        test.asked();
        test.rule("components=204", answer);
        test.wait(Duration::from_secs(600));
        assert_eq!(test.state().status, status);
        let asked = test.asked().len();
        assert!((1..=11).contains(&asked), "{status:?}: {asked}");
        // What was known before stays.
        assert_eq!(test.state().runs.len(), 3);
        // It recovers by itself.
        test.unrule();
        test.wait(Duration::from_secs(301));
        assert_eq!(test.state().status, BungieStatus::Ready);
        assert!(test.state().fireteam.is_some());
    }
}

#[test]
fn a_requested_wait_is_kept_even_on_refresh() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    test.rule("components=204", error(200, 36, 900));
    test.wait(Duration::from_secs(10));
    test.asked();
    for _ in 0..8 {
        test.wait(Duration::from_secs(100));
        test.tracker.command(Command::Refresh);
    }
    assert!(test.asked().is_empty());
    test.wait(Duration::from_secs(200));
    assert!(!test.asked().is_empty());

    // Also if the answer itself was fine.
    let mut test = Test::new();
    let slow = json!({ "Response": [{ "membershipType": 3, "membershipId": "77" }],
        "ErrorCode": 1, "ThrottleSeconds": 50 });
    let body = slow.to_string().into_bytes();
    test.rule("/Search", Ok(Response { status: 200, body }));
    test.wait(Duration::from_secs(49));
    assert_eq!(test.asked().len(), 1);
    test.wait(Duration::from_secs(2));
    assert_eq!(test.state().status, BungieStatus::Ready);
}

#[test]
fn a_requested_wait_outlives_a_new_key_or_name() {
    for (key, name) in [(KEY.replace('0', "f"), "Me#0042"), (KEY.into(), "Other#1")] {
        let mut test = Test::new();
        test.wait(Duration::from_secs(1));
        test.rule("components=204", error(200, 36, 900));
        test.wait(Duration::from_secs(10));
        test.unrule();
        test.asked();
        // Also if the key is gone in between.
        test.account(None, name);
        test.wait(Duration::from_secs(100));
        test.account(Some(&key), name);
        test.tracker.command(Command::Refresh);
        test.wait(Duration::from_secs(700));
        assert_eq!(test.asked().len(), 0);
        assert_eq!(test.state().status, BungieStatus::RateLimited);
        test.wait(Duration::from_secs(200));
        assert_eq!(test.state().status, BungieStatus::Ready);
    }

    // Waiting for other reasons is over once the user changes something.
    let mut test = Test::new();
    test.rule("/Search", Err(Unreachable));
    test.wait(Duration::from_secs(5));
    test.unrule();
    test.account(Some(KEY), "Other#1");
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().status, BungieStatus::Ready);
}

#[test]
fn a_requested_wait_starts_when_the_answer_arrives() {
    struct Slow(Fake);
    const TIME: Duration = Duration::from_millis(30);
    impl Transport for Slow {
        fn send(&mut self, request: &Request, key: &Secret) -> Answer {
            std::thread::sleep(TIME);
            self.0.send(request, key)
        }
    }
    let mut test = Test::new();
    test.rule("/Search", error(200, 36, 900));
    test.tracker = Tracker::new(Box::new(Slow(test.bungie.clone())));
    test.tracker.command(Command::Playing(true));
    test.account(Some(KEY), "Me#0042");
    let due = test.step().unwrap();
    assert!(due >= test.now + TIME + Duration::from_secs(900));
}

/// The newest run, with these entries in its report: a membership and values.
fn reported(entries: Vec<(&str, Value)>) -> BungieRun {
    let entry = |(id, values): (&str, Value)| {
        json!({ "player": { "destinyUserInfo": { "membershipId": id, "displayName": id } },
            "values": values })
    };
    let entries: Vec<Value> = entries.into_iter().map(entry).collect();
    let mut test = Test::new();
    test.rule("CarnageReport", ok(json!({ "entries": entries })));
    test.wait(Duration::from_secs(1));
    test.open(3);
    test.run(3).clone()
}

/// Reports the user's two entries in this order and in the other one.
fn both_ways(first: Value, second: Value) -> [BungieRun; 2] {
    let (a, b) = (("77", first), ("77", second));
    [reported(vec![a.clone(), b.clone()]), reported(vec![b, a])]
}

#[test]
fn a_run_is_completed_if_any_entry_of_the_user_is() {
    let done = |value| json!({ "completed": stat(value), "completionReason": stat(0.0) });
    for run in both_ways(done(0.0), done(1.0)) {
        assert_eq!(run.result.as_deref(), Some("Completed"));
    }
    for run in both_ways(done(0.0), done(0.0)) {
        assert_eq!(run.result.as_deref(), Some("Not completed"));
    }
    // Entries without a result change nothing.
    for run in both_ways(done(1.0), json!({})) {
        assert_eq!(run.result.as_deref(), Some("Completed"));
    }
}

#[test]
fn a_standing_counts_before_completed() {
    let standing = |text| {
        json!({ "completed": stat(1.0),
            "standing": { "basic": { "value": 1.0, "displayValue": text } } })
    };
    for other in [0.0, 1.0] {
        for run in both_ways(json!({ "completed": stat(other) }), standing("Defeat")) {
            assert_eq!(run.result.as_deref(), Some("Defeat"));
        }
    }
    for run in both_ways(standing("Defeat"), standing("Victory")) {
        assert_eq!(run.result.as_deref(), Some("Victory"));
    }
}

#[test]
fn the_duration_is_that_of_the_run_and_is_not_added_up() {
    let lasted = |value| json!({ "activityDurationSeconds": stat(value) });
    for (other, expected) in [
        (lasted(1234.0), 1234),
        (lasted(900.0), 1234),
        (json!({}), 1234),
    ] {
        for run in both_ways(lasted(1234.0), other.clone()) {
            assert_eq!(run.duration, Some(Duration::from_secs(expected)));
        }
    }
}

#[test]
fn unknown_kills_and_deaths_stay_unknown() {
    let count = |name: &str, value| json!({ name: stat(value) });
    let players = |run: &BungieRun| {
        let of = |p: &RunPlayer| (p.kills, p.deaths);
        details(run).players.iter().map(of).collect::<Vec<_>>()
    };
    // The user twice, and a friend about whom nothing is known.
    let both = json!({ "kills": stat(5.0), "deaths": stat(1.0) });
    for (first, second, expected) in [
        (both.clone(), both.clone(), (Some(10), Some(2))),
        (both.clone(), json!({}), (Some(5), Some(1))),
        (json!({}), both.clone(), (Some(5), Some(1))),
        (both, count("kills", 2.0), (Some(7), Some(1))),
        (
            count("deaths", 4.0),
            count("kills", 0.0),
            (Some(0), Some(4)),
        ),
    ] {
        let run = reported(vec![("78", json!({})), ("77", first), ("77", second)]);
        assert_eq!((run.kills, run.deaths), expected);
        assert_eq!(players(&run), [expected, (None, None)]);
    }
    // Known in no entry: the history still says something about the user.
    let run = reported(vec![("77", json!({})), ("77", json!({}))]);
    assert_eq!(players(&run), [(None, None)]);
    assert_eq!((run.kills, run.deaths), (Some(3), Some(1)));
    // Another player's entries are put together in the same way.
    let friend = |values| ("78", values);
    let run = reported(vec![
        friend(count("kills", 4.0)),
        friend(count("kills", 3.0)),
    ]);
    assert_eq!(players(&run), [(Some(7), None)]);
}

#[test]
fn a_run_with_two_characters_is_put_together_without_a_report() {
    let period = "2026-12-31T06:00:00Z";
    for (first, second) in [(0.0, 1.0), (1.0, 0.0)] {
        let mut test = Test::new();
        test.rule("CarnageReport", error(404, 1653, 0));
        for (character, completed) in [("Character/11/", first), ("Character/12/", second)] {
            let run = past(3, 600, period, completed);
            test.rule(character, ok(json!({ "activities": [run] })));
        }
        test.wait(Duration::from_secs(1));
        test.open(3);
        let [run] = &test.state().runs[..] else {
            panic!("{:?}", test.state().runs);
        };
        assert_eq!(run.result.as_deref(), Some("Completed"));
        assert_eq!((run.kills, run.deaths), (Some(6), Some(2)));
        assert_eq!(run.duration, Some(Duration::from_secs(600)));
    }
}

#[test]
fn missing_and_private_data_leaves_the_rest_alone() {
    // No transitory data: the activity stays.
    let mut test = Test::new();
    let started = "2026-12-31T07:30:38Z";
    let only_activity = json!({ "characterActivities": { "data": {
        "12": { "dateActivityStarted": started, "currentActivityHash": 500 } } } });
    test.rule("components=204", ok(only_activity));
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().fireteam, None);
    let BungieActivity::In { name, .. } = &test.state().activity else {
        panic!("{:?}", test.state().activity);
    };
    assert_eq!(name.as_deref(), Some("Last Wish"));

    // Hidden activities, histories and reports, and an unknown name.
    let mut test = Test::new();
    let hidden = json!({ "characterActivities": { "privacy": 2 },
        "profileTransitoryData": { "privacy": 2, "data": { "partyMembers": [] } } });
    test.rule("components=204", ok(hidden));
    test.rule("Character/11/", error(500, 1665, 0));
    test.rule("CarnageReport", error(404, 1653, 0));
    test.rule("Definition/600/", ok(Value::Null));
    test.wait(Duration::from_secs(1));
    test.open(3);
    let state = test.state();
    assert_eq!(state.status, BungieStatus::Ready);
    assert_eq!(state.activity, BungieActivity::Unavailable);
    assert_eq!(state.fireteam, None);
    assert_eq!(state.history, HistoryState::Ready);
    assert_eq!(state.runs.len(), 2);
    assert_eq!(state.runs[0].name.as_deref(), Some("Unknown activity"));
    assert!(matches!(state.runs[0].report, RunReport::Failed(_)));
    assert_eq!(state.runs[0].kills, Some(3));

    let mut test = Test::new();
    test.rule("/Stats/Activities/", error(500, 1665, 0));
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().history, HistoryState::Unavailable);
    assert!(test.state().runs.is_empty());

    // The whole profile.
    for answer in [
        error(500, 1665, 0),
        ok(json!({ "profile": { "privacy": 2 } })),
    ] {
        let mut test = Test::new();
        test.rule("components=100", answer);
        test.wait(Duration::from_secs(1));
        assert_eq!(test.state().status, BungieStatus::Private);
    }

    // Entries without anything useful in them.
    let mut test = Test::new();
    let odd = json!({ "activities": [{}, 5, null, { "activityDetails": {} },
        { "activityDetails": { "instanceId": "9", "referenceId": 500 } }] });
    test.rule("Character/12/", ok(odd));
    test.rule("CarnageReport", ok(json!({ "entries": [{}, null] })));
    test.wait(Duration::from_secs(1));
    test.open(9);
    let run = test.run(9);
    assert_eq!((run.duration, &run.result), (None, &None));
    assert_eq!(run.completed, None);
    let nobody = RunPlayer {
        name: "Unknown player".into(),
        ..RunPlayer::default()
    };
    assert_eq!(details(run).players, [nobody.clone(), nobody]);
}

#[test]
fn of_several_accounts_the_one_played_last_is_used() {
    let mut test = Test::new();
    let found = json!([
        { "membershipType": 1, "membershipId": "71", "crossSaveOverride": 0 },
        { "membershipType": 2, "membershipId": "72", "crossSaveOverride": 3 },
        { "membershipType": 3, "membershipId": "77", "crossSaveOverride": 3 },
    ]);
    test.rule("/Search", ok(found));
    let old = json!({ "profile": { "data": {
        "characterIds": ["5"], "dateLastPlayed": "2019-01-01T00:00:00Z" } } });
    test.rule("/1/Profile/71/", ok(old));
    test.wait(Duration::from_secs(1));
    let asked = test.asked();
    assert!(
        !asked.iter().any(|p| p.contains("/72/")),
        "replaced by cross save"
    );
    assert!(asked.iter().any(|p| p.contains("/1/Profile/71/")));
    assert!(asked.iter().any(|p| p.contains("/3/Account/77/")));
    assert!(!asked.iter().any(|p| p.contains("/Account/71/")));
}

#[test]
fn a_match_between_players_shows_victory_or_defeat() {
    let mut test = Test::new();
    let mut run = past(8, 600, "2026-12-31T07:00:00Z", 1.0);
    run["values"]["standing"] = json!({ "basic": { "value": 1.0, "displayValue": "Defeat" } });
    test.rule("Character/12/", ok(json!({ "activities": [run] })));
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().runs[0].result.as_deref(), Some("Defeat"));
    // The text says nothing about that, so it is known separately.
    assert_eq!(test.state().runs[0].completed, Some(true));
}

#[test]
fn a_failed_run_is_not_completed_even_if_the_player_stayed() {
    let mut test = Test::new();
    let mut run = past(8, 600, "2026-12-31T07:00:00Z", 1.0);
    run["values"]["completionReason"] = stat(2.0);
    test.rule("Character/12/", ok(json!({ "activities": [run] })));
    test.wait(Duration::from_secs(1));
    assert_eq!(test.run(8).completed, Some(false));
    assert_eq!(test.run(8).result.as_deref(), Some("Not completed"));
}

#[test]
fn completed_runs_can_be_shown_alone_without_another_request() {
    // Every tenth run was completed: 10, 20, 30 and 40. The newest is 49.
    let runs: Vec<Value> = (1..50)
        .map(|id| {
            let period = format!("2026-12-30T10:{id:02}:00Z");
            past(id, 500, &period, f64::from(u8::from(id % 10 == 0)))
        })
        .collect();
    let mut test = Test::new();
    test.rule("Character/12/", ok(json!({ "activities": runs })));
    // Run 1 of the other character has the same number.
    test.rule("Character/11/", ok(json!({ "activities": [] })));
    test.wait(Duration::from_secs(1));
    let shown = |only| {
        let runs = test.state().shown_runs(only);
        runs.map(|run| run.id).collect::<Vec<_>>()
    };
    assert_eq!(shown(false), (1..50).rev().collect::<Vec<_>>());
    assert_eq!(shown(true), [40, 30, 20, 10]);
}

/// Runs with these numbers. A higher one is newer.
fn many(ids: impl IntoIterator<Item = i64>, activity: fn(i64) -> u32) -> Answer {
    let run = |id: i64| {
        let period = format!("2026-12-30T{:02}:{:02}:00Z", id / 60, id % 60);
        past(id, activity(id), &period, f64::from(u8::from(id % 2 == 0)))
    };
    let runs: Vec<Value> = ids.into_iter().map(run).collect();
    ok(json!({ "activities": runs }))
}

fn run_ids(test: &Test, only_completed: bool) -> Vec<i64> {
    let runs = test.state().shown_runs(only_completed);
    runs.map(|run| run.id).collect()
}

#[test]
fn the_newest_50_runs_of_all_characters_are_kept() {
    let mut test = Test::new();
    // 80 runs, and in number 40 the user played both characters.
    test.rule(
        "Character/11/",
        many((1..=79).step_by(2).chain([40]), |_| 500),
    );
    test.rule("Character/12/", many((2..=80).step_by(2), |_| 500));
    test.wait(Duration::from_secs(1));
    let newest: Vec<i64> = (31..=80).rev().collect();
    assert_eq!(newest.len(), MAX_RUNS);
    assert_eq!(run_ids(&test, false), newest);
    assert_eq!(test.run(40).kills, Some(6), "both parts");
    // Only out of those, so fewer.
    let completed: Vec<i64> = newest.into_iter().filter(|id| id % 2 == 0).collect();
    assert_eq!(run_ids(&test, true), completed);
    let asked = test.asked();
    let histories = asked.iter().filter(|p| p.contains("/Stats/Activities/"));
    assert_eq!(histories.count(), 2, "one for each character");
    assert!(!asked.iter().any(|p| p.contains("CarnageReport")));
}

#[test]
fn an_open_run_stays_after_a_refresh() {
    let mut test = Test::new();
    test.rule("Character/11/", ok(json!({ "activities": [] })));
    test.rule("Character/12/", many(1..=50, |_| 500));
    test.wait(Duration::from_secs(1));
    test.open(1);
    assert!(matches!(test.run(1).report, RunReport::Ready(_)));
    // Three more, so that the three oldest are no longer in the answer.
    test.rule("Character/12/", many(4..=53, |_| 500));
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(1));
    assert!(matches!(test.run(1).report, RunReport::Ready(_)));
    assert_eq!(test.state().runs.len(), MAX_RUNS + 1);
    assert_eq!(run_ids(&test, false), (4..=53).rev().collect::<Vec<_>>());
    // Also if it is in the answer, but behind the newest ones.
    test.rule("Character/11/", many([1], |_| 500));
    test.wait(Duration::from_secs(10));
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().runs.iter().filter(|r| r.id == 1).count(), 1);
    // Closed, so it is gone the next time.
    test.tracker.command(Command::OpenRun(None));
    test.wait(Duration::from_secs(10));
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().runs.len(), MAX_RUNS);
}

#[test]
fn each_activity_is_named_once_and_the_live_data_goes_on() {
    let mut test = Test::new();
    test.rule("DestinyActivityDefinition/", name("Some Place"));
    test.rule("Character/11/", ok(json!({ "activities": [] })));
    // 50 runs of 25 activities.
    test.rule(
        "Character/12/",
        many(1..=50, |id| 1000 + (id as u32).div_ceil(2)),
    );
    let mut asked = Vec::new();
    let mut loading = 0;
    for _ in 0..60 {
        test.step();
        let one = test.asked();
        assert!(one.len() <= 1, "one at a time: {one:?}");
        asked.extend(one);
        loading += usize::from(test.state().runs.iter().any(|run| run.name.is_none()));
        // Each answer takes a second.
        test.now += Duration::from_secs(1);
    }
    assert!(loading > 20, "shown without names meanwhile");
    let names: Vec<_> = asked
        .iter()
        .filter_map(|path| path.split("DestinyActivityDefinition/").nth(1))
        .filter(|hash| *hash != "500/")
        .collect();
    let newest_first: Vec<_> = (1001..=1025).rev().map(|hash| format!("{hash}/")).collect();
    assert_eq!(names, newest_first);
    // Never long without the live data.
    let live = asked.iter().enumerate();
    let live: Vec<_> = live
        .filter(|(_, path)| path.contains("components=204"))
        .map(|(at, _)| at)
        .collect();
    assert!(live.len() >= 9, "{asked:?}");
    assert!(live.windows(2).all(|pair| pair[1] - pair[0] <= 6));
    let runs = &test.state().runs;
    assert!(runs.iter().all(|r| r.name.as_deref() == Some("Some Place")));
}

#[test]
fn a_report_is_asked_for_once_and_only_while_the_run_is_open() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    test.asked();
    let reports = |test: &Test| {
        let asked = test.asked();
        asked.iter().filter(|p| p.contains("CarnageReport")).count()
    };
    test.tracker.command(Command::OpenRun(Some(3)));
    assert_eq!(test.run(3).report, RunReport::Loading);
    // Closed before anything was sent.
    test.tracker.command(Command::OpenRun(None));
    test.wait(Duration::from_secs(20));
    assert_eq!(reports(&test), 0);
    assert_eq!(test.run(3).report, RunReport::NotAsked);

    for _ in 0..3 {
        test.open(3);
        test.tracker.command(Command::OpenRun(None));
    }
    assert_eq!(reports(&test), 1);
    // One that is not in the list.
    test.open(12345);
    assert_eq!(reports(&test), 0);

    // Also while Destiny is closed.
    test.tracker.command(Command::Playing(false));
    test.wait(Duration::from_secs(100));
    test.asked();
    test.open(2);
    assert_eq!(test.asked().len(), 1);
    assert!(matches!(test.run(2).report, RunReport::Ready(_)));
}

#[test]
fn a_failed_report_says_why_and_can_be_tried_again() {
    let page = |status| {
        Ok(Response {
            status,
            body: Vec::new(),
        })
    };
    let unreadable = "Limiter could not read Bungie's report.";
    for (answer, part) in [
        (error(404, 1653, 0), "Bungie has no report for this run."),
        (error(500, 1665, 0), "The report is private."),
        (
            error(500, 1626, 0),
            "Bungie answered with an error (HTTP 500, code 1626).",
        ),
        (
            error(404, 1601, 0),
            "Bungie answered with an error (HTTP 404, code 1601).",
        ),
        (page(500), "Bungie answered with an error (HTTP 500)."),
        (page(200), "Bungie answered with an error (HTTP 200)."),
        (ok(json!({ "entries": [] })), unreadable),
        (ok(Value::Null), unreadable),
        (Err(Unreachable), BungieStatus::Offline.help()),
        (error(503, 5, 0), BungieStatus::Maintenance.help()),
    ] {
        let mut test = Test::new();
        test.wait(Duration::from_secs(1));
        test.asked();
        test.rule("CarnageReport", answer);
        test.open(3);
        let RunReport::Failed(why) = &test.run(3).report else {
            panic!("{part}: {:?}", test.run(3).report);
        };
        assert_eq!(why, part);
        assert_eq!(test.asked().len(), 1);
        // What the history says stays.
        assert_eq!(test.run(3).kills, Some(3));
        test.unrule();
        test.open(3);
        assert!(matches!(test.run(3).report, RunReport::Ready(_)), "{part}");
        assert_eq!(test.state().status, BungieStatus::Ready);
    }
}

/// The requests since the last call: the host and whether it is for a report.
#[test]
fn a_failure_is_forgotten_with_its_run() {
    let mut test = Test::new();
    test.rule("PostGameCarnageReport/", error(404, 1653, 0));
    test.wait(Duration::from_secs(1));
    test.open(3);
    assert!(matches!(test.run(3).report, RunReport::Failed(_)));
    // It stays while the run is in the list.
    test.tracker.command(Command::OpenRun(None));
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(10));
    assert!(matches!(test.run(3).report, RunReport::Failed(_)));
    // Gone from the list, and back.
    test.rule("Character/12/", ok(json!({ "activities": [] })));
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(10));
    assert!(test.state().runs.iter().all(|run| run.id != 3));
    test.unrule();
    test.tracker.command(Command::Refresh);
    test.wait(Duration::from_secs(10));
    assert_eq!(test.run(3).report, RunReport::NotAsked);
}

fn hosts(test: &Test) -> Vec<(Host, bool)> {
    let asked = std::mem::take(&mut test.bungie.0.lock().unwrap().asked);
    let of = |r: &Request| (r.host, r.path.contains("CarnageReport"));
    asked.iter().map(of).collect()
}

/// `www.bungie.net` redirects reports with this answer.
fn redirected(answer: Answer, stats: Answer) -> Test {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    {
        let bungie = test.bungie.0.lock().unwrap();
        assert!(bungie.asked.iter().all(|r| r.host == Host::Www));
    }
    test.asked();
    test.rule("CarnageReport", answer);
    test.bungie.0.lock().unwrap().stats = Some(stats);
    test
}

fn some_report() -> Answer {
    let card = json!({ "membershipId": "77", "displayName": "Me" });
    ok(json!({ "entries": [{ "player": { "destinyUserInfo": card },
        "values": { "kills": stat(12.0) },
        "extended": { "values": { "precisionKills": stat(1.0) } } }] }))
}

#[test]
fn a_redirected_report_comes_from_the_second_host_from_then_on() {
    let page = |status, body: &str| {
        Ok(Response {
            status,
            body: body.into(),
        })
    };
    for answer in [
        page(301, ""),
        page(302, "<a href=\"https://example.com/\">moved</a>"),
        error(307, 1, 0),
        error(308, 1653, 0),
    ] {
        let mut test = redirected(answer, some_report());
        test.open(3);
        let (first, second) = ((Host::Www, true), (Host::Stats, true));
        assert_eq!(hosts(&test), [first, second]);
        assert_eq!(test.run(3).kills, Some(12));
        // The same path at both, and the key.
        test.open(2);
        assert_eq!(hosts(&test), [second], "straight there");
        // Everything else stays where it was.
        test.tracker.command(Command::Refresh);
        test.wait(Duration::from_secs(60));
        let others = hosts(&test);
        assert!(others.len() > 10);
        assert!(others.iter().all(|asked| *asked == (Host::Www, false)));
        // Also with another key or name.
        test.account(Some(KEY), "Me#0043");
        test.wait(Duration::from_secs(1));
        hosts(&test);
        test.open(3);
        assert_eq!(hosts(&test), [second]);
        let bungie = test.bungie.0.lock().unwrap();
        assert!(bungie.keys.iter().all(|key| key == KEY));
    }
}

#[test]
fn a_failure_at_the_second_host_is_shown_and_stops_nothing_else() {
    let page = |status| {
        Ok(Response {
            status,
            body: Vec::new(),
        })
    };
    for (answer, expected) in [
        (error(404, 1653, 0), "Bungie has no report for this run."),
        (
            error(500, 1618, 0),
            "Bungie answered with an error (HTTP 500, code 1618).",
        ),
        (
            page(302),
            "Bungie points to another address (HTTP 302). Limiter does not follow.",
        ),
        (Err(Unreachable), BungieStatus::Offline.help()),
        (page(503), BungieStatus::Maintenance.help()),
        (error(401, 2101, 0), BungieStatus::WrongKey.help()),
    ] {
        let mut test = redirected(page(302), answer);
        test.open(3);
        assert_eq!(hosts(&test), [(Host::Www, true), (Host::Stats, true)]);
        assert_eq!(test.run(3).report, RunReport::Failed(expected.into()));
        assert_eq!(test.state().status, BungieStatus::Ready);
        // Not again by itself, and the live data goes on.
        test.wait(Duration::from_secs(60));
        let others = hosts(&test);
        assert!(others.len() >= 11, "{others:?}");
        assert!(others.iter().all(|asked| *asked == (Host::Www, false)));
        test.bungie.0.lock().unwrap().stats = Some(some_report());
        test.open(3);
        assert_eq!(test.run(3).kills, Some(12));
    }
}

#[test]
fn a_requested_wait_also_holds_between_the_two_hosts() {
    let mut test = redirected(error(302, 1, 50), some_report());
    test.open(3);
    test.wait(Duration::from_secs(49));
    assert_eq!(hosts(&test), [(Host::Www, true)]);
    assert_eq!(test.run(3).report, RunReport::Loading);
    test.wait(Duration::from_secs(2));
    assert!(hosts(&test).contains(&(Host::Stats, true)));
    assert_eq!(test.run(3).kills, Some(12));

    // And if the second one asks for it, for everything.
    let mut test = redirected(error(302, 1, 0), error(200, 36, 900));
    test.open(3);
    hosts(&test);
    test.wait(Duration::from_secs(800));
    test.open(3);
    assert_eq!(hosts(&test), []);
    assert_eq!(test.state().status, BungieStatus::RateLimited);
}

#[test]
fn opening_a_run_does_not_shorten_a_wait_bungie_asked_for() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    test.rule("CarnageReport", error(200, 36, 900));
    test.open(3);
    test.asked();
    test.unrule();
    for id in [3, 2, 3, 2] {
        test.open(id);
        test.wait(Duration::from_secs(100));
        assert_eq!(test.asked().len(), 0);
        assert_eq!(test.run(id).report, RunReport::Loading);
        assert_eq!(test.state().status, BungieStatus::RateLimited);
    }
    // It comes by itself, but only for the run that is open.
    test.wait(Duration::from_secs(600));
    assert!(matches!(test.run(2).report, RunReport::Ready(_)));
    assert_eq!(test.run(3).report, RunReport::NotAsked);
}

#[test]
fn a_report_has_the_details_of_each_player() {
    let entry = |id: &str, class: &str, played: f64| {
        json!({
            "player": { "destinyUserInfo": { "membershipId": id, "displayName": id },
                "characterClass": class },
            "values": {
                "completed": stat(1.0), "completionReason": stat(0.0),
                "activityDurationSeconds": stat(1000.0), "timePlayedSeconds": stat(played),
                "kills": stat(40.0), "deaths": stat(0.0), "assists": stat(6.0),
            },
            "extended": { "values": {
                "precisionKills": stat(11.0), "weaponKillsGrenade": stat(5.0),
                "weaponKillsMelee": stat(4.0), "weaponKillsSuper": stat(0.0),
            }},
        })
    };
    let report = |period: &str, modes: Value, started: Value| {
        json!({ "period": period, "activityWasStartedFromBeginning": started,
            "activityDetails": { "modes": modes },
            "entries": [entry("78", "Titan", 400.0),
                entry("77", "Hunter", 700.0), entry("77", "Warlock", 700.0)] })
    };
    let read = |report: Value| {
        let mut test = Test::new();
        test.rule("CarnageReport", ok(report));
        test.wait(Duration::from_secs(1));
        test.open(3);
        details(test.run(3)).clone()
    };
    let now = "2026-12-31T06:00:00Z";
    let raid = read(report(now, json!([7, 4]), json!(true)));
    assert_eq!(raid.from_start, Some(true));
    assert_eq!(
        raid.players[0],
        RunPlayer {
            name: "77".into(),
            class: "Hunter, Warlock".into(),
            completed: Some(true),
            // Not longer than the run.
            time_played: Some(Duration::from_secs(1000)),
            kills: Some(80),
            deaths: Some(0),
            assists: Some(12),
            precision_kills: Some(22),
            grenade_kills: Some(10),
            melee_kills: Some(8),
            super_kills: Some(0),
            weapons: Vec::new(),
        }
    );
    assert_eq!(raid.players[1].time_played, Some(Duration::from_secs(400)));
    assert_eq!(raid.players.len(), 2);

    // Only shown where it means something.
    for (period, modes, started, expected) in [
        (now, json!([7, 4]), json!(false), Some(false)),
        (now, json!([7, 4]), Value::Null, None),
        (now, json!([5, 73]), json!(false), None),
        ("2021-05-22T17:00:00Z", json!([7, 4]), json!(false), None),
    ] {
        assert_eq!(read(report(period, modes, started)).from_start, expected);
    }
}

/// A weapon in a report, with its kills and precision kills.
fn used(hash: u32, kills: Option<f64>, precision: Option<f64>) -> Value {
    let mut values = json!({});
    if let Some(kills) = kills {
        values["uniqueWeaponKills"] = stat(kills);
    }
    if let Some(precision) = precision {
        values["uniqueWeaponPrecisionKills"] = stat(precision);
    }
    json!({ "referenceId": hash, "values": values })
}

/// Run 3 has these entries: a membership and the weapons. Every weapon has a
/// name. The run is not open yet.
fn armed(entries: Vec<(&str, Vec<Value>)>) -> Test {
    let entry = |(id, weapons): (&str, Vec<Value>)| {
        json!({ "player": { "destinyUserInfo": { "membershipId": id, "displayName": id } },
            "values": {},
            "extended": { "values": { "precisionKills": stat(1.0) }, "weapons": weapons } })
    };
    let entries: Vec<Value> = entries.into_iter().map(entry).collect();
    let mut test = Test::new();
    test.rule("CarnageReport", ok(json!({ "entries": entries })));
    let named = json!({ "displayProperties": { "name": "Some Gun" } });
    test.rule("InventoryItemDefinition/", ok(named));
    test.wait(Duration::from_secs(1));
    test.asked();
    test
}

fn simple(hashes: impl IntoIterator<Item = u32>) -> Vec<Value> {
    let weapon = |hash| used(hash, Some(1.0), Some(0.0));
    hashes.into_iter().map(weapon).collect()
}

/// The weapons whose names were asked for since the last call.
fn weapons_asked(test: &Test) -> Vec<u32> {
    let asked = test.asked().into_iter();
    asked
        .filter_map(|path| {
            let hash = path.split("InventoryItemDefinition/").nth(1)?;
            hash.trim_end_matches('/').parse().ok()
        })
        .collect()
}

fn weapon_names(test: &Test, player: usize) -> Vec<Option<&str>> {
    let weapons = details(test.run(3)).players[player].weapons.iter();
    weapons.map(|weapon| weapon.name.as_deref()).collect()
}

#[test]
fn weapons_are_put_together_and_sorted_by_kills() {
    let mut test = armed(vec![
        ("78", simple([5])),
        (
            "77",
            vec![
                used(1, Some(3.0), Some(1.0)),
                used(2, Some(8.0), None),
                used(3, None, None),
                used(4, Some(0.0), Some(0.0)),
                json!({}),
                Value::Null,
            ],
        ),
        // The user again, after coming back.
        (
            "77",
            vec![used(1, Some(9.0), Some(4.0)), used(2, None, Some(2.0))],
        ),
    ]);
    test.open(3);
    let weapon = |hash, kills, precision_kills| RunWeapon {
        hash,
        name: Some("Some Gun".into()),
        kills,
        precision_kills,
    };
    assert_eq!(
        details(test.run(3)).players[0].weapons,
        [
            weapon(1, Some(12), Some(5)),
            weapon(2, Some(8), Some(2)),
            weapon(4, Some(0), Some(0)),
            weapon(3, None, None),
        ]
    );
    // Once each, and not those of the other player.
    assert_eq!(weapons_asked(&test), [1, 2, 4, 3]);
    assert_eq!(weapon_names(&test, 1), [None]);

    // Another player with a weapon that is known already.
    test.tracker.command(Command::OpenPlayer(Some(1)));
    test.wait(Duration::from_secs(1));
    assert_eq!(weapons_asked(&test), [5]);
    test.tracker.command(Command::OpenRun(None));
    test.open(3);
    assert_eq!(weapons_asked(&test), Vec::<u32>::new());
}

#[test]
fn a_weapon_without_a_name_does_not_stop_the_others() {
    let empty = json!({ "displayProperties": { "name": " " } });
    for (answer, times) in [
        (error(404, 1653, 0), 1),
        (error(500, 1618, 0), 1),
        (ok(empty), 1),
        (ok(Value::Null), 1),
        // Not the fault of the weapon, so it is tried again, but not forever.
        (Err(Unreachable), 3),
        (error(503, 5, 0), 3),
        (error(200, 36, 60), 3),
    ] {
        let mut test = armed(vec![("77", simple([1, 2, 3]))]);
        test.rule("InventoryItemDefinition/1/", answer);
        // Also without the lookups of the current activity.
        test.tracker.command(Command::Playing(false));
        test.wait(Duration::from_secs(60));
        test.asked();
        test.open(3);
        test.wait(Duration::from_secs(3600));
        let gun = Some("Some Gun");
        assert_eq!(weapon_names(&test, 0), [Some("Unknown weapon"), gun, gun]);
        let asked = weapons_asked(&test);
        let count = |hash| asked.iter().filter(|h| **h == hash).count();
        assert_eq!((count(1), count(2), count(3)), (times, 1, 1), "{asked:?}");
        assert_eq!(asked[..3], [1, 2, 3], "the others come before trying again");

        // Not again when it is opened again, only with the Refresh button.
        test.open(3);
        test.tracker.command(Command::OpenPlayer(Some(0)));
        test.wait(Duration::from_secs(600));
        assert_eq!(weapons_asked(&test), Vec::<u32>::new());
        test.unrule();
        test.tracker.command(Command::Refresh);
        test.wait(Duration::from_secs(600));
        assert_eq!(weapons_asked(&test), [1]);
        assert_eq!(weapon_names(&test, 0), [gun; 3]);
    }

    // With a key that no longer works, nothing is asked any more.
    let mut test = armed(vec![("77", simple([1, 2]))]);
    test.rule("InventoryItemDefinition/", error(401, 2101, 0));
    test.open(3);
    test.wait(Duration::from_secs(600));
    assert_eq!(weapons_asked(&test).len(), 1);
    assert_eq!(weapon_names(&test, 0), [Some("Unknown weapon"); 2]);
}

#[test]
fn the_current_activity_comes_before_the_weapons() {
    let mut test = armed(vec![("77", simple([1, 2]))]);
    test.rule("components=204", live(700, "2026-12-31T08:10:00Z"));
    test.rule("DestinyActivityDefinition/700/", name("Next"));
    test.tracker.command(Command::OpenRun(Some(3)));
    test.step();
    assert!(test.asked()[0].contains("CarnageReport"));
    // Now the live data is due.
    test.now += Duration::from_secs(5);
    let mut asked = Vec::new();
    for _ in 0..4 {
        test.step();
        let one = test.asked();
        assert_eq!(one.len(), 1, "one at a time: {one:?}");
        asked.extend(one);
    }
    for (path, part) in asked.iter().zip([
        "components=204",
        "DestinyActivityDefinition/700/",
        "InventoryItemDefinition/1/",
        "InventoryItemDefinition/2/",
    ]) {
        assert!(path.contains(part), "{asked:?}");
    }
}

#[test]
fn a_requested_wait_also_holds_for_weapons() {
    let mut test = armed(vec![("77", simple([1, 2])), ("78", simple([3]))]);
    let slow = json!({ "Response": { "displayProperties": { "name": "Slow Gun" } },
        "ErrorCode": 1, "ThrottleSeconds": 50 });
    let body = slow.to_string().into_bytes();
    test.rule(
        "InventoryItemDefinition/1/",
        Ok(Response { status: 200, body }),
    );
    test.open(3);
    assert_eq!(weapons_asked(&test), [1]);
    for player in [1, 0, 1] {
        test.tracker.command(Command::OpenPlayer(Some(player)));
        test.wait(Duration::from_secs(15));
        assert_eq!(test.asked().len(), 0);
    }
    test.wait(Duration::from_secs(10));
    assert_eq!(weapons_asked(&test), [3], "only the player who is open");
    assert_eq!(weapon_names(&test, 0), [Some("Slow Gun"), None]);
}

#[test]
fn names_nobody_looks_at_any_more_are_not_asked_for() {
    let mut test = armed(vec![("77", simple([1, 2, 3])), ("78", simple([4, 5, 6]))]);
    test.tracker.command(Command::OpenRun(Some(3)));
    test.step();
    test.step();
    assert_eq!(weapons_asked(&test), [1]);
    test.tracker.command(Command::OpenPlayer(Some(1)));
    test.step();
    assert_eq!(weapons_asked(&test), [4]);
    // The row is closed, there is no such player, or the panel is closed.
    for command in [
        Command::OpenPlayer(None),
        Command::OpenPlayer(Some(99)),
        Command::OpenRun(None),
    ] {
        test.tracker.command(command);
        test.wait(Duration::from_secs(60));
        assert_eq!(weapons_asked(&test), Vec::<u32>::new());
    }
    // Trying a report again keeps the player.
    test.open(3);
    assert_eq!(weapons_asked(&test), [2, 3]);
    test.tracker.command(Command::OpenPlayer(None));
    test.tracker.command(Command::OpenRun(Some(3)));
    test.wait(Duration::from_secs(60));
    assert_eq!(weapons_asked(&test), Vec::<u32>::new());
}

#[test]
fn only_so_many_names_of_weapons_are_kept() {
    let mut test = armed(vec![("77", simple(1..401)), ("78", simple(1001..1401))]);
    test.open(3);
    assert_eq!(weapons_asked(&test).len(), 400);
    // The second player's push out the first one's, and nothing goes on forever.
    for (player, expected) in [(1, 400), (1, 0), (0, 400), (0, 0)] {
        test.tracker.command(Command::OpenPlayer(Some(player)));
        test.wait(Duration::from_secs(60));
        assert_eq!(weapons_asked(&test).len(), expected);
        assert!(weapon_names(&test, player).iter().all(Option::is_some));
    }
}

#[test]
fn a_new_key_or_name_forgets_the_old_player() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    assert_eq!(test.state().runs.len(), 3);
    test.account(None, "Me#0042");
    test.step();
    assert_eq!(*test.state(), BungieState::default());
    test.asked();
    test.wait(Duration::from_secs(600));
    assert!(test.asked().is_empty(), "the key was removed");
}

#[test]
fn keys_and_names_are_checked() {
    assert_eq!(parse_key(&format!(" {KEY}\n")), Some(Secret::new(KEY)));
    for bad in [
        "",
        "short",
        "0123456789abcdef\r\nX: 1",
        "0123456789 abcdef0123",
    ] {
        assert_eq!(parse_key(bad), None);
    }
    assert_eq!(parse_name(" A # B#0042 "), Some(("A # B", 42)));
    for bad in [
        "",
        "Name",
        "#1234",
        "Name#",
        "Name#12345",
        "Name#12a4",
        "Name#+123",
    ] {
        assert_eq!(parse_name(bad), None, "{bad}");
    }
}

#[test]
fn the_key_is_in_no_debug_output() {
    let mut test = Test::new();
    test.wait(Duration::from_secs(1));
    let command = Command::Account {
        key: parse_key(KEY),
        name: "Me#0042".into(),
    };
    let asked = &test.bungie.0.lock().unwrap().asked;
    for output in [
        format!("{command:?}"),
        format!("{:?}", test.tracker.state()),
        format!("{asked:?}"),
    ] {
        assert!(!output.contains(KEY), "{output}");
    }
}

#[test]
fn the_worker_publishes_and_stops() {
    struct Counted {
        fake: Fake,
        _alive: Arc<()>,
    }
    impl Transport for Counted {
        fn send(&mut self, request: &Request, key: &Secret) -> Answer {
            self.fake.send(request, key)
        }
    }
    let fake = Test::new().bungie;
    let alive = Arc::new(());
    let (sender, states) = std::sync::mpsc::channel();
    let transport = Counted {
        fake,
        _alive: alive.clone(),
    };
    let worker = Worker::start(Box::new(transport), move |state| {
        let _ = sender.send(state);
    })
    .unwrap();
    worker.send(Command::Playing(true));
    worker.send(Command::Account {
        key: parse_key(KEY),
        name: "Me#0042".into(),
    });
    let wait = Duration::from_secs(10);
    let ready = std::iter::from_fn(|| states.recv_timeout(wait).ok())
        .find(|state| state.runs.len() == 3 && state.status == BungieStatus::Ready);
    assert!(ready.is_some());
    drop(worker);
    let started = Instant::now();
    while Arc::strong_count(&alive) > 1 {
        assert!(started.elapsed() < Duration::from_secs(2), "still running");
        std::thread::sleep(Duration::from_millis(5));
    }
}
