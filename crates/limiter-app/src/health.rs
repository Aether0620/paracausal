//! The line that the test log gets once a minute: how much Limiter, Destiny and
//! the PC use, and what Limiter was doing. To find out what makes the game slow.
//!
//! Only numbers, and names that Limiter itself gives to things. The name of the
//! graphics card is the only one from the PC.

use std::collections::BTreeMap;
use std::time::Duration;

use limiter_model::{Port, RealWindow, WindowNumbers};
use limiter_net::CaptureMode;
use limiter_platform::health::{Health, ProcessMemory};
use serde_json::{json, Value};

use crate::test_log::Fields;

/// Time from one line to the next.
pub const GAP: Duration = Duration::from_secs(60);

/// What the controller counts from one line to the next, while the log is on.
#[derive(Default)]
pub struct Counts {
    packets: BTreeMap<Port, u64>,
    /// The most messages that waited at once.
    queue: usize,
    /// The longest time that anything took.
    longest: Duration,
}

impl Counts {
    pub fn packet(&mut self, port: Port) {
        *self.packets.entry(port).or_default() += 1;
    }

    /// Something was handled in this time, while so much else waited.
    pub fn handled(&mut self, waiting: usize, time: Duration) {
        self.queue = self.queue.max(waiting);
        self.longest = self.longest.max(time);
    }
}

/// What is on, as far as it can cost something.
pub struct On {
    pub overlay: bool,
    pub crosshair: bool,
    /// Traffic is handled, and not paused.
    pub traffic: bool,
}

fn megabytes(bytes: u64) -> Value {
    (bytes as f64 / 1e5).round().mul_add(0.1, 0.0).into()
}

fn milliseconds(time: Duration) -> Value {
    (time.as_micros() as f64 / 1000.0).into()
}

fn memory(memory: ProcessMemory) -> Value {
    json!({
        "private_mb": megabytes(memory.private),
        "working_set_mb": megabytes(memory.working_set),
    })
}

/// limiter-net's own numbers. Reading them starts some of them over, so only for
/// the line.
pub fn engine(ports: impl IntoIterator<Item = (Port, limiter_net::Health)>) -> Value {
    let ports = ports.into_iter().map(|(port, numbers)| {
        let numbers = json!({
            "mode": match numbers.mode {
                CaptureMode::Off => "off",
                CaptureMode::Watching => "watching",
                CaptureMode::Diverting => "diverting",
            },
            "switches": numbers.switches,
            "last_switch_ms": milliseconds(numbers.last_switch),
            "longest_switch_ms": milliseconds(numbers.longest_switch),
            "packets": numbers.packets,
            "longest_delay_ms": milliseconds(numbers.longest_delay),
            "held": numbers.held,
            "events_waiting": numbers.events_waiting,
            "most_events": numbers.most_events,
            "packets_waiting": numbers.packets_waiting,
            "most_packets": numbers.most_packets,
        });
        (port.label().to_owned(), numbers)
    });
    Value::Object(ports.collect())
}

/// What Windows says about a window, which can differ from what Limiter thinks.
pub fn real_window(real: Option<RealWindow>) -> Value {
    real.map_or(Value::Null, |real| {
        let place = real.place;
        json!({
            "visible": real.visible,
            "cloaked": real.cloaked,
            "blank": real.blank,
            "topmost": real.topmost,
            "place": [place.x, place.y, place.width, place.height],
        })
    })
}

/// The fields of the line. What is not known is left out.
///
/// `engine` is from [`engine`].
pub fn line(
    health: Health,
    windows: &[WindowNumbers],
    counts: &Counts,
    on: &On,
    engine: Option<Value>,
) -> Fields {
    let own = health.own;
    let mut limiter = json!({
        "handles": own.handles,
        "gdi": own.gdi,
        "user": own.user,
        "threads": own.threads,
        "cpu_ms": milliseconds(own.cpu),
    });
    if let Some(used) = health.memory {
        limiter["private_mb"] = megabytes(used.private);
        limiter["working_set_mb"] = megabytes(used.working_set);
    }
    let mut fields = vec![("limiter", limiter)];
    fields.extend(health.game.map(|game| ("destiny", memory(game))));
    fields.extend(health.system.map(|(used, all)| {
        let system = json!({"used_mb": megabytes(used), "all_mb": megabytes(all)});
        ("memory", system)
    }));
    fields.extend(health.gpu.map(|gpu| {
        let mut card = json!({"name": gpu.name});
        for (name, bytes) in [("used_mb", gpu.used), ("limiter_mb", gpu.own)] {
            if let Some(bytes) = bytes {
                card[name] = megabytes(bytes);
            }
        }
        ("gpu", card)
    }));
    let windows = windows.iter().map(|window| {
        json!({
            "window": window.name,
            "exists": window.exists,
            "shown": window.real.is_some_and(|real| real.is_shown()),
            "windows_says": real_window(window.real),
            "size": [window.width, window.height],
            "repaints": window.repaints,
            "longest_ms": milliseconds(window.longest),
        })
    });
    fields.push(("windows", windows.collect()));
    let packets = Port::ALL.into_iter().map(|port| {
        let count = counts.packets.get(&port).copied().unwrap_or_default();
        (port.label().to_owned(), count.into())
    });
    fields.push(("packets", Value::Object(packets.collect())));
    fields.push((
        "controller",
        json!({"most_waiting": counts.queue, "longest_ms": milliseconds(counts.longest)}),
    ));
    fields.push((
        "on",
        json!({"overlay": on.overlay, "crosshair": on.crosshair, "traffic": on.traffic}),
    ));
    fields.extend(engine.map(|engine| ("engine", engine)));
    fields
}

#[cfg(test)]
mod tests {
    use limiter_platform::health::{Gpu, OwnNumbers};

    use super::*;

    fn text(fields: &Fields) -> String {
        let fields = fields
            .iter()
            .map(|(name, value)| format!("\"{name}\":{value}"));
        fields.collect::<Vec<_>>().join(",")
    }

    #[test]
    fn the_engine_has_its_numbers_for_every_port() {
        let numbers = limiter_net::Health {
            mode: CaptureMode::Watching,
            switches: 2,
            last_switch: Duration::from_micros(1500),
            longest_switch: Duration::from_micros(2500),
            packets: 3,
            longest_delay: Duration::from_micros(40),
            held: 4,
            events_waiting: 5,
            most_events: 6,
            packets_waiting: 7,
            most_packets: 8,
        };
        let diverting = limiter_net::Health {
            mode: CaptureMode::Diverting,
            ..numbers
        };
        let off = limiter_net::Health {
            mode: CaptureMode::Off,
            ..numbers
        };
        let ports = [
            (Port::P3074, numbers),
            (Port::P30k, diverting),
            (Port::P7500, off),
        ];
        let engine = engine(ports);
        assert_eq!(
            engine["3074"],
            json!({
                "mode": "watching", "switches": 2, "last_switch_ms": 1.5,
                "longest_switch_ms": 2.5, "packets": 3, "longest_delay_ms": 0.04, "held": 4,
                "events_waiting": 5, "most_events": 6, "packets_waiting": 7, "most_packets": 8,
            })
        );
        assert_eq!(engine["30K"]["mode"], "diverting");
        assert_eq!(engine["7500"]["mode"], "off");
        assert_eq!(engine.as_object().unwrap().len(), 3);
    }

    #[test]
    fn the_line_has_every_number_and_leaves_out_what_is_not_known() {
        let on = On {
            overlay: true,
            crosshair: false,
            traffic: true,
        };
        let mut counts = Counts::default();
        for _ in 0..3 {
            counts.packet(Port::P30k);
        }
        counts.handled(2, Duration::from_micros(1500));
        counts.handled(1, Duration::from_micros(200));
        let memory = ProcessMemory {
            private: 123_456_789,
            working_set: 50_000_000,
        };
        let health = Health {
            memory: Some(memory),
            own: OwnNumbers {
                handles: 700,
                gdi: 20,
                user: 30,
                threads: 40,
                cpu: Duration::from_millis(1234),
            },
            game: Some(memory),
            system: Some((8_000_000_000, 16_000_000_000)),
            gpu: Some(Gpu {
                name: "Some card".into(),
                used: Some(4_000_000_000),
                own: None,
            }),
        };
        let window = WindowNumbers {
            name: "Run timer",
            exists: true,
            real: Some(RealWindow {
                visible: true,
                topmost: true,
                place: limiter_model::ScreenRect {
                    x: 5,
                    y: 6,
                    width: 200,
                    height: 40,
                },
                ..Default::default()
            }),
            width: 200,
            height: 40,
            repaints: 600,
            longest: Duration::from_micros(250),
        };
        let line = line(health, &[window], &counts, &on, Some(json!({"own": 1})));
        assert_eq!(
            text(&line),
            concat!(
                r#""limiter":{"cpu_ms":1234.0,"gdi":20,"handles":700,"private_mb":123.5,"#,
                r#""threads":40,"user":30,"working_set_mb":50.0},"#,
                r#""destiny":{"private_mb":123.5,"working_set_mb":50.0},"#,
                r#""memory":{"all_mb":16000.0,"used_mb":8000.0},"#,
                r#""gpu":{"name":"Some card","used_mb":4000.0},"#,
                r#""windows":[{"exists":true,"longest_ms":0.25,"repaints":600,"shown":true,"#,
                r#""size":[200,40],"window":"Run timer","windows_says":{"blank":false,"cloaked":false,"#,
                r#""place":[5,6,200,40],"topmost":true,"visible":true}}],"#,
                r#""packets":{"27K":0,"3074":0,"30K":3,"7500":0},"#,
                r#""controller":{"longest_ms":1.5,"most_waiting":2},"#,
                r#""on":{"crosshair":false,"overlay":true,"traffic":true},"#,
                r#""engine":{"own":1}"#,
            )
        );

        let line = super::line(Health::default(), &[], &Counts::default(), &on, None);
        let names: Vec<_> = line.iter().map(|(name, _)| *name).collect();
        let expected = ["limiter", "windows", "packets", "controller", "on"];
        assert_eq!(names, expected);
    }
}
