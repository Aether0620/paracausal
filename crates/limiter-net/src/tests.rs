//! Worker tests with a fake driver. The real driver is never opened.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use limiter_core::{
    Command, Config, DivertAddress, Event, ModuleId, PacketOutcome, ProviderId, RawPacket, Reason,
    Switch, ACK, PSH,
};

use crate::capture::{Channel, Driver, Message, Mode};
use crate::worker::{DRAIN_LIMIT, QUIET};
use crate::{Events, Limiter, NetError, Notice};

mod switching;

const PATIENCE: Duration = Duration::from_secs(10);

/// An open handle, as the driver sees it.
struct Handle {
    id: usize,
    provider: ProviderId,
    mode: Mode,
    stopped: bool,
    queue: VecDeque<RawPacket>,
}

/// The network with the driver in it, after the source of WinDivert 2.2.2:
///
/// - A diverting handle takes a packet, and the ones that watch do not see it until
///   it is sent again. Without one they get a copy, and the packet goes on.
/// - A handle that was stopped takes nothing new, but can still be emptied.
/// - It takes packets even before the call that opens it returns.
#[derive(Default)]
struct State {
    handles: Vec<Handle>,
    clock: i64,
    /// Everything that got to the game or the server, in order.
    wire: Vec<RawPacket>,
    /// What this program sent.
    sent: Vec<RawPacket>,
    filters: Vec<String>,
    modes: Vec<Mode>,
    open: usize,
    closed: usize,
    checksums: usize,
    open_errors: VecDeque<NetError>,
    /// Only for handles of this mode.
    mode_errors: Vec<(Mode, NetError)>,
    /// Opening a handle of this mode does not return.
    hold: Option<Mode>,
    /// These arrive right after the clock is read the next time.
    after_clock: Vec<RawPacket>,
    recv_errors: u32,
    send_error: Option<u32>,
    panic_on_send: bool,
}

impl State {
    fn stamped(&mut self, packet: &RawPacket) -> RawPacket {
        self.clock += 1;
        let mut packet = packet.clone();
        packet.addr.0[..8].copy_from_slice(&self.clock.to_le_bytes());
        packet
    }

    /// A packet passes the place where handles watch.
    fn pass(&mut self, packet: RawPacket) {
        let copy = self.stamped(&packet);
        let provider = provider_of(&packet);
        for handle in &mut self.handles {
            if handle.provider == provider && handle.mode == Mode::Watch && !handle.stopped {
                handle.queue.push_back(copy.clone());
            }
        }
        self.wire.push(packet);
    }

    /// A packet comes from the game or the server.
    fn arrive(&mut self, packet: RawPacket) {
        let stamped = self.stamped(&packet);
        let provider = provider_of(&packet);
        let diverting = self
            .handles
            .iter_mut()
            .find(|h| h.provider == provider && h.mode == Mode::Divert && !h.stopped);
        match diverting {
            Some(handle) => handle.queue.push_back(stamped),
            None => self.pass(packet),
        }
    }

    /// Open handles for a provider.
    fn live(&self, provider: ProviderId) -> Vec<Mode> {
        let mine = self.handles.iter().filter(|h| h.provider == provider);
        mine.map(|handle| handle.mode).collect()
    }
}

fn provider_of(packet: &RawPacket) -> ProviderId {
    let port = u16::from_be_bytes([packet.data[20], packet.data[21]]);
    ProviderId::ALL
        .into_iter()
        .find(|provider| provider.ports().contains(&port))
        .expect("only inbound packets of a provider")
}

/// Packets are compared with what was injected, which has no time stamp.
fn unstamped(data: &[u8], address: &DivertAddress) -> RawPacket {
    let mut addr = *address;
    addr.0[..8].fill(9);
    RawPacket {
        data: data.to_vec(),
        addr,
    }
}

#[derive(Default)]
struct Fake {
    state: Mutex<State>,
    changed: Condvar,
}

impl Fake {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Handles opened and closed so far.
    fn handles(&self) -> (usize, usize) {
        let state = self.state();
        (state.open, state.closed)
    }

    fn inject(&self, packet: RawPacket) {
        self.state().arrive(packet);
        self.changed.notify_all();
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        self.changed.notify_all();
    }

    fn wait(&self, wanted: impl Fn(&State) -> bool) {
        let state = self.state();
        let (_state, timeout) = self
            .changed
            .wait_timeout_while(state, PATIENCE, |state| !wanted(state))
            .unwrap();
        assert!(!timeout.timed_out(), "nothing happened");
    }

    /// Waits until only handles of these modes are open for a provider.
    fn wait_live(&self, provider: ProviderId, modes: &[Mode]) {
        self.wait(|state| state.live(provider) == modes);
    }
}

struct FakeDriver(Arc<Fake>);
struct FakeChannel {
    fake: Arc<Fake>,
    id: usize,
}

impl Driver for FakeDriver {
    fn open(&self, filter: &str, mode: Mode) -> Result<Arc<dyn Channel>, NetError> {
        let provider = ProviderId::ALL
            .into_iter()
            .find(|provider| provider.filter() == filter)
            .unwrap_or_else(|| panic!("no provider has the filter {filter}"));
        let mut state = self.0.state();
        state.filters.push(filter.to_owned());
        state.modes.push(mode);
        self.0.changed.notify_all();
        if let Some(error) = state.open_errors.pop_front() {
            return Err(error);
        }
        if let Some(at) = state.mode_errors.iter().position(|(m, _)| *m == mode) {
            return Err(state.mode_errors.remove(at).1);
        }
        state.open += 1;
        let id = state.open;
        state.handles.push(Handle {
            id,
            provider,
            mode,
            stopped: false,
            queue: VecDeque::new(),
        });
        self.0.changed.notify_all();
        // Not forever, or a failing test hangs when it drops the limiter.
        let held = |state: &mut State| state.hold == Some(mode);
        let waited = self.0.changed.wait_timeout_while(state, PATIENCE, held);
        drop(waited);
        Ok(Arc::new(FakeChannel {
            fake: Arc::clone(&self.0),
            id,
        }))
    }

    fn clock(&self) -> i64 {
        let mut state = self.0.state();
        state.clock += 1;
        let now = state.clock;
        for packet in std::mem::take(&mut state.after_clock) {
            state.arrive(packet);
        }
        drop(state);
        self.0.changed.notify_all();
        now
    }

    fn time(&self, ticks: i64) -> Duration {
        Duration::from_micros(ticks.try_into().unwrap())
    }
}

impl FakeChannel {
    fn handle<'a>(&self, state: &'a mut State) -> &'a mut Handle {
        let mut handles = state.handles.iter_mut();
        handles.find(|handle| handle.id == self.id).unwrap()
    }
}

impl Channel for FakeChannel {
    fn recv(&self, buffer: &mut [u8]) -> Result<Option<(usize, DivertAddress)>, u32> {
        let mut state = self.fake.state();
        loop {
            if state.recv_errors > 0 {
                state.recv_errors -= 1;
                return Err(31);
            }
            let handle = self.handle(&mut state);
            if let Some(packet) = handle.queue.pop_front() {
                buffer[..packet.data.len()].copy_from_slice(&packet.data);
                return Ok(Some((packet.data.len(), packet.addr)));
            }
            if handle.stopped {
                return Ok(None);
            }
            state = self.fake.changed.wait(state).unwrap();
        }
    }

    fn send(&self, data: &[u8], address: &DivertAddress) -> Result<(), u32> {
        // Read this before taking the lock, so the panic does not poison it
        // and take the other handles with it.
        let panic = self.fake.state().panic_on_send;
        assert!(!panic, "expected by the panic test");
        let mut state = self.fake.state();
        if let Some(code) = state.send_error {
            return Err(code);
        }
        let packet = unstamped(data, address);
        state.sent.push(packet.clone());
        match self.handle(&mut state).mode {
            Mode::Divert => state.pass(packet),
            Mode::Watch => state.wire.push(packet),
        }
        self.fake.changed.notify_all();
        Ok(())
    }

    fn calculate_checksums(&self, _data: &mut [u8], _address: &mut DivertAddress) {
        self.fake.state().checksums += 1;
    }

    fn stop_receiving(&self) {
        // Set under the lock, so that a reader about to wait does not miss it.
        let mut state = self.fake.state();
        self.handle(&mut state).stopped = true;
        drop(state);
        self.fake.changed.notify_all();
    }
}

impl Drop for FakeChannel {
    fn drop(&mut self) {
        let mut state = self.fake.state();
        let at = state.handles.iter().position(|h| h.id == self.id).unwrap();
        let handle = state.handles.remove(at);
        // Like the real one, it lets go of the packets nobody read.
        if handle.mode == Mode::Divert {
            for packet in handle.queue {
                let packet = unstamped(&packet.data, &packet.addr);
                state.pass(packet);
            }
        }
        state.closed += 1;
        drop(state);
        self.fake.changed.notify_all();
    }
}

fn start() -> (Limiter, Arc<Fake>, Events) {
    start_with(QUIET)
}

/// `quiet` is how long it goes on diverting after the last need.
fn start_with(quiet: Duration) -> (Limiter, Arc<Fake>, Events) {
    let fake = Arc::new(Fake::default());
    let driver = Arc::new(FakeDriver(Arc::clone(&fake)));
    let limiter = Limiter::with_driver(driver, quiet).unwrap();
    let events = limiter.subscribe();
    (limiter, fake, events)
}

/// Reads events up to the first that matches.
fn expect(events: &Events, wanted: impl Fn(&Notice) -> bool) {
    let limit = Instant::now() + PATIENCE;
    loop {
        let left = limit.saturating_duration_since(Instant::now());
        let event = events.recv_timeout(left).expect("the event never came");
        if wanted(&event.notice) {
            return;
        }
    }
}

fn enable(limiter: &Limiter, module: ModuleId, on: bool) {
    limiter.send(Command::Enable(module, on)).unwrap();
}

fn set(limiter: &Limiter, switch: Switch, on: bool) {
    limiter.send(Command::Set(switch, on)).unwrap();
}

/// Starts a 3074 worker that diverts, and lets download through.
fn divert_3074(limiter: &Limiter, events: &Events) {
    enable(limiter, ModuleId::Pve, true);
    set(limiter, Switch::PveOutbound, true);
    expect(events, |n| switched(n, Switch::PveOutbound, true));
}

fn switched(notice: &Notice, wanted: Switch, state: bool) -> bool {
    matches!(notice, Notice::Engine(Event::SwitchChanged { switch, on, .. })
        if *switch == wanted && *on == state)
}

fn ipv4(protocol: u8, body: &[u8]) -> RawPacket {
    let total = u16::try_from(20 + body.len()).unwrap().to_be_bytes();
    let mut data = vec![
        0x45, 0, total[0], total[1], 0, 1, 0x40, 0, 64, protocol, 0, 0,
    ];
    data.extend([10, 0, 0, 1, 192, 168, 1, 10]);
    data.extend(body);
    RawPacket {
        data,
        addr: DivertAddress([9; 80]),
    }
}

/// An inbound UDP packet.
fn udp(port: u16, fill: u8) -> RawPacket {
    let mut body = port.to_be_bytes().to_vec();
    body.extend([0xC3, 0x50, 0, 0, 0, 0]);
    body.extend([fill; 500]);
    ipv4(17, &body)
}

/// An inbound TCP segment with data.
fn tcp(port: u16, seq: u32) -> RawPacket {
    let mut body = port.to_be_bytes().to_vec();
    body.extend([0xC3, 0x50]);
    body.extend(seq.to_be_bytes());
    body.extend([0, 0, 0, 9, 5 << 4, PSH | ACK, 1, 0, 0, 0, 0, 0]);
    body.extend([7; 100]);
    ipv4(6, &body)
}

/// An inbound TCP segment without data.
fn tcp_ack(port: u16, seq: u32, ack: u32) -> RawPacket {
    let mut body = port.to_be_bytes().to_vec();
    body.extend([0xC3, 0x50]);
    body.extend(seq.to_be_bytes());
    body.extend(ack.to_be_bytes());
    body.extend([5 << 4, ACK, 1, 0, 0, 0, 0, 0]);
    ipv4(6, &body)
}

fn wait_held(limiter: &Limiter, provider: ProviderId, held: usize) {
    let limit = Instant::now() + PATIENCE;
    while limiter.snapshot(provider).unwrap().held != held {
        assert!(Instant::now() < limit, "the snapshot is out of date");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn held_notice(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::Engine(Event::Packet {
            outcome: PacketOutcome::Held,
            ..
        })
    )
}

/// A replayed 30K segment keeps its sequence number and payload. Only the
/// checksum is redone, so the raw bytes are not compared.
fn assert_replayed_segment(packet: &RawPacket, seq: u32) {
    assert_eq!(packet.data.len(), 40 + 100);
    assert_eq!(&packet.data[24..28], &seq.to_be_bytes());
    assert_eq!(&packet.data[40..], &[7; 100]);
    assert_eq!(packet.addr, DivertAddress([9; 80]));
}

#[test]
fn the_handle_is_only_open_while_a_module_is_enabled() {
    let (limiter, fake, events) = start();
    assert_eq!(fake.state().open, 0);
    enable(&limiter, ModuleId::Pvp, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    assert_eq!(fake.state().filters, [ProviderId::Players27k.filter()]);
    fake.inject(udp(27_100, 1));
    expect(&events, |n| {
        matches!(n, Notice::Engine(Event::Packet { .. }))
    });
    // It was only watched.
    assert!(fake.state().sent.is_empty());
    assert_eq!(fake.state().wire, [udp(27_100, 1)]);
    enable(&limiter, ModuleId::Pvp, false);
    expect(&events, |n| *n == Notice::CaptureStopped);
    assert_eq!(fake.handles(), (1, 1));
    // And again.
    enable(&limiter, ModuleId::Pvp, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    limiter.stop();
    assert_eq!(fake.handles(), (2, 2));
}

#[test]
fn blocked_packets_are_replayed_in_order_with_gaps() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Pvp, true);
    set(&limiter, Switch::PvpInbound, true);
    expect(&events, |n| switched(n, Switch::PvpInbound, true));
    for fill in 1..=5 {
        fake.inject(udp(27_100, fill));
        expect(&events, held_notice);
    }
    wait_held(&limiter, ProviderId::Players27k, 5);
    let start = Instant::now();
    set(&limiter, Switch::PvpInbound, false);
    // Disabling must not cut the replay short.
    enable(&limiter, ModuleId::Pvp, false);
    fake.wait(|state| state.sent.len() == 5);
    assert!(start.elapsed() >= Duration::from_millis(40));
    let expected: Vec<_> = (1..=5).map(|fill| udp(27_100, fill)).collect();
    assert_eq!(fake.state().sent, expected);
    expect(&events, |n| *n == Notice::CaptureStopped);
}

#[test]
fn stopping_releases_held_packets_and_drains_the_driver() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    {
        // Packets the driver already has when the app stops.
        let mut state = fake.state();
        (2..10).for_each(|n| state.arrive(tcp(30_000, n * 1000)));
    }
    limiter.stop();
    let state = fake.state();
    assert_eq!(state.sent.len(), 9);
    assert_eq!(state.open, state.closed);
    // Replayed segments are edited, so their checksums are redone.
    assert!(state.checksums >= 1);
}

#[test]
fn stopping_drops_what_the_udp_blocks_hold() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Pve, true);
    set(&limiter, Switch::PveInbound, true);
    expect(&events, |n| switched(n, Switch::PveInbound, true));
    fake.inject(udp(3074, 1));
    expect(&events, held_notice);
    limiter.stop();
    assert!(fake.state().sent.is_empty());
}

#[test]
fn flush_and_settings_reach_their_provider() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Pve, true);
    set(&limiter, Switch::PveInbound, true);
    expect(&events, |n| switched(n, Switch::PveInbound, true));
    fake.inject(udp(3074, 1));
    expect(&events, held_notice);
    limiter
        .send(Command::Flush {
            provider: ProviderId::Xbox3074,
            inbound: None,
        })
        .unwrap();
    fake.wait(|state| state.sent == [udp(3074, 1)]);

    enable(&limiter, ModuleId::Api, true);
    let auto_untick = Some(Duration::from_millis(50));
    limiter
        .send(Command::Configure(Config::Api { auto_untick }))
        .unwrap();
    set(&limiter, Switch::Api, true);
    expect(&events, |n| switched(n, Switch::Api, false));
}

#[test]
fn dropping_the_limiter_closes_every_handle() {
    let (limiter, fake, _events) = start();
    enable(&limiter, ModuleId::Pve, true);
    enable(&limiter, ModuleId::Api, true);
    fake.wait(|state| state.open == 2);
    drop(limiter);
    assert_eq!(fake.state().closed, 2);
}

#[test]
fn a_panic_closes_the_handle_and_spares_the_other_workers() {
    let (limiter, fake, events) = start();
    divert_3074(&limiter, &events);
    fake.state().panic_on_send = true;
    fake.inject(udp(3074, 1));
    expect(&events, |n| *n == Notice::Error(NetError::WorkerCrashed));
    assert!(fake.state().handles.is_empty());
    let snapshot = limiter.snapshot(ProviderId::Xbox3074).unwrap();
    assert!(snapshot.modules.iter().all(|module| !module.enabled));
    assert_eq!(
        limiter.send(Command::Enable(ModuleId::Pve, true)),
        Err(NetError::Stopped)
    );
    fake.state().panic_on_send = false;
    enable(&limiter, ModuleId::Api, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
}

#[test]
fn a_blocked_driver_disables_the_modules() {
    let (limiter, fake, events) = start();
    fake.state().open_errors.push_back(NetError::DriverBlocked);
    enable(&limiter, ModuleId::Solo, true);
    expect(&events, |n| *n == Notice::Error(NetError::DriverBlocked));
    expect(&events, |n| {
        *n == Notice::Engine(Event::ModuleEnabled {
            module: ModuleId::Solo,
            on: false,
        })
    });
    // It was not retried, and a new attempt works.
    assert_eq!(fake.state().filters.len(), 1);
    enable(&limiter, ModuleId::Solo, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
}

#[test]
fn unknown_open_errors_are_retried() {
    let (limiter, fake, events) = start();
    let error = NetError::from_open(1234);
    fake.state()
        .open_errors
        .extend([error.clone(), error.clone()]);
    enable(&limiter, ModuleId::Solo, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    assert_eq!(fake.state().filters.len(), 3);
}

#[test]
fn a_failing_handle_is_replaced_a_few_times() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Pve, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    // One bad handle: replaced, and the modules stay enabled.
    fake.change(|state| state.recv_errors = 11);
    expect(&events, |n| *n == Notice::CaptureStopped);
    expect(&events, |n| *n == Notice::CaptureStarted);
    fake.inject(udp(3074, 1));
    expect(&events, |n| {
        matches!(n, Notice::Engine(Event::Packet { .. }))
    });

    // It never works again: give up and turn the module off.
    fake.state().recv_errors = u32::MAX;
    fake.changed.notify_all();
    expect(&events, |n| {
        *n == Notice::Engine(Event::ModuleEnabled {
            module: ModuleId::Pve,
            on: false,
        })
    });
    let state = fake.state();
    assert_eq!(state.open, state.closed);
    drop(state);
    fake.state().recv_errors = 0;
}

#[test]
fn send_errors_are_reported_but_not_for_every_packet() {
    let (limiter, fake, events) = start();
    divert_3074(&limiter, &events);
    fake.state().send_error = Some(1232);
    let start = Instant::now();
    for fill in 0..20 {
        fake.inject(udp(3074, fill));
    }
    expect(&events, |n| {
        *n == Notice::Error(NetError::Os {
            call: "WinDivertSend",
            code: 1232,
        })
    });
    limiter.stop();
    let more = events
        .try_iter()
        .filter(|event| matches!(event.notice, Notice::Error(_)))
        .count();
    // One a second at most, should this PC be that slow.
    let seconds = usize::try_from(start.elapsed().as_secs()).unwrap();
    assert!(more <= seconds, "{more} more in {seconds} s");
}

#[test]
fn deadlines_run_without_traffic() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Revive, true);
    set(&limiter, Switch::Revive, true);
    expect(&events, |n| switched(n, Switch::Revive, true));
    let mut token = udp(27_100, 1);
    token.data.resize(28 + 1220, 1);
    let total = u16::try_from(token.data.len()).unwrap().to_be_bytes();
    token.data[2..4].copy_from_slice(&total);
    fake.inject(token);
    let start = Instant::now();
    expect(&events, |n| {
        *n == Notice::Engine(Event::SwitchChanged {
            switch: Switch::Revive,
            on: false,
            reason: Reason::Finished,
        })
    });
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn the_address_has_the_size_windivert_expects() {
    assert_eq!(size_of::<DivertAddress>(), 80);
    assert_eq!(align_of::<DivertAddress>(), 8);
}

#[test]
fn a_missing_or_wrong_dll_gives_a_clear_error() {
    let missing = Path::new("no-such-folder").join("WinDivert.dll");
    let error = Limiter::start(&missing).err();
    assert_eq!(error, Some(NetError::DllMissing(missing)));

    // This source file is no DLL.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tests.rs");
    let error = Limiter::start(&source).err();
    assert!(matches!(error, Some(NetError::DllInvalid { .. })));

    // A Windows DLL without the WinDivert functions.
    let root = std::env::var_os("SystemRoot").map_or("C:\\Windows".into(), PathBuf::from);
    let error = Limiter::start(&root.join("System32\\version.dll")).err();
    let text = error.map(|error| error.to_string()).unwrap_or_default();
    assert!(text.contains("WinDivertOpen"), "{text}");
}

#[test]
fn open_errors_are_translated() {
    for (code, error) in [
        (2, NetError::DriverMissing),
        (5, NetError::NotAdministrator),
        (577, NetError::DriverUnsigned),
        (654, NetError::DriverConflict),
        (1275, NetError::DriverBlocked),
        (1753, NetError::FilteringServiceOff),
    ] {
        assert_eq!(NetError::from_open(code), error);
    }
}

#[test]
fn one_failed_attempt_is_for_all_waiting_modules() {
    let (limiter, fake, _events) = start();
    let modules = [
        ModuleId::Revive,
        ModuleId::Solo,
        ModuleId::Pvp,
        ModuleId::PvpAlt,
        ModuleId::SizeFilter27k,
    ];
    {
        // Opening waits for this lock, so every command is there by then.
        let mut state = fake.state();
        state.open_errors.extend(vec![NetError::DriverBlocked; 20]);
        for module in modules {
            enable(&limiter, module, true);
        }
    }
    limiter.stop();
    let tries = fake.state().filters.len();
    assert!(tries <= 2, "{tries} tries");
}

#[test]
fn a_panic_while_tcp_data_is_held_closes_the_handle() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    wait_held(&limiter, ProviderId::Tcp30k, 1);

    // A bare acknowledgement passes and is sent, which panics the worker
    // while the data segment is still held.
    fake.state().panic_on_send = true;
    fake.inject(tcp_ack(30_000, 1100, 9));
    expect(&events, |n| *n == Notice::Error(NetError::WorkerCrashed));
    assert!(fake.state().handles.is_empty());
    let snapshot = limiter.snapshot(ProviderId::Tcp30k).unwrap();
    assert_eq!(snapshot.held, 0);
    assert!(snapshot.modules.iter().all(|module| !module.enabled));
    assert!(fake.state().sent.is_empty());
    assert_eq!(
        limiter.send(Command::Enable(ModuleId::Instance, true)),
        Err(NetError::Stopped)
    );
}

#[test]
fn a_panic_in_one_worker_leaves_held_packets_in_another() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    wait_held(&limiter, ProviderId::Tcp30k, 1);

    divert_3074(&limiter, &events);
    fake.state().panic_on_send = true;
    fake.inject(udp(3074, 1));
    expect(&events, |n| *n == Notice::Error(NetError::WorkerCrashed));
    // Only the 3074 handle is gone.
    assert!(fake.state().live(ProviderId::Xbox3074).is_empty());
    fake.wait_live(ProviderId::Tcp30k, &[Mode::Divert]);
    let crashed = limiter.snapshot(ProviderId::Xbox3074).unwrap();
    assert!(crashed.modules.iter().all(|module| !module.enabled));
    // The 30K worker still holds its data and its handle is still open.
    assert_eq!(limiter.snapshot(ProviderId::Tcp30k).unwrap().held, 1);

    fake.state().panic_on_send = false;
    set(&limiter, Switch::Instance, false);
    fake.wait(|state| state.sent.len() == 1);
    assert_replayed_segment(&fake.state().sent[0], 1000);

    limiter.stop();
    let state = fake.state();
    assert_eq!(state.open, state.closed);
}

#[test]
fn dropping_the_limiter_while_tcp_data_is_held_sends_it_and_closes_the_handle() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    wait_held(&limiter, ProviderId::Tcp30k, 1);

    drop(limiter);
    let state = fake.state();
    assert_eq!(state.sent.len(), 1);
    assert_replayed_segment(&state.sent[0], 1000);
    assert!(state.checksums >= 1);
    assert_eq!(state.open, state.closed);
}

#[test]
fn a_replaced_handle_carries_held_tcp_data_and_the_old_one_is_closed() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    wait_held(&limiter, ProviderId::Tcp30k, 1);

    {
        // Exactly enough for one failing handle.
        let mut state = fake.state();
        state.recv_errors = 11;
    }
    fake.changed.notify_all();
    expect(&events, |n| *n == Notice::CaptureStopped);
    expect(&events, |n| {
        *n == Notice::Error(NetError::Os {
            call: "WinDivertRecv",
            code: 31,
        })
    });
    expect(&events, |n| *n == Notice::CaptureStarted);
    fake.wait_live(ProviderId::Tcp30k, &[Mode::Divert]);
    wait_held(&limiter, ProviderId::Tcp30k, 1);

    // The held segment goes out through the new handle.
    set(&limiter, Switch::Instance, false);
    fake.wait(|state| state.sent.len() == 1);
    assert_replayed_segment(&fake.state().sent[0], 1000);

    limiter.stop();
    let state = fake.state();
    assert_eq!(state.open, state.closed);
}

/// The untick is there before the new handle is, and releases what is held.
#[test]
fn an_untick_right_after_a_handle_broke_still_sends_what_is_held() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    {
        // Closing the broken handle waits for this lock, so both are there by then.
        let _state = fake.state();
        let broken = Message::ReaderDone {
            capture: 2,
            error: Some(31),
        };
        let worker = limiter.worker(ProviderId::Tcp30k).unwrap();
        worker.messages.send(broken).unwrap();
        set(&limiter, Switch::Instance, false);
    }
    expect(&events, |n| switched(n, Switch::Instance, false));
    limiter.stop();
    let state = fake.state();
    assert_eq!(state.sent.len(), 1);
    assert_replayed_segment(&state.sent[0], 1000);
}

/// The PC stands still for longer than closing may take.
#[test]
fn a_stall_while_closing_loses_no_packet() {
    let (limiter, fake, events) = start();
    divert_3074(&limiter, &events);
    let packets: Vec<_> = (0..200).map(|fill| udp(3074, fill)).collect();
    {
        let mut state = fake.state();
        enable(&limiter, ModuleId::Pve, false);
        packets.iter().for_each(|p| state.arrive(p.clone()));
        std::thread::sleep(DRAIN_LIMIT + Duration::from_millis(200));
    }
    expect(&events, |n| *n == Notice::CaptureStopped);
    limiter.stop();
    assert!(fake.state().sent == packets, "packets were lost");
}

#[test]
fn a_send_failure_is_reported_and_the_handle_is_still_closed_on_stop() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Instance, true);
    set(&limiter, Switch::Instance, true);
    expect(&events, |n| switched(n, Switch::Instance, true));
    fake.state().send_error = Some(1232);
    fake.inject(tcp(30_000, 1000));
    expect(&events, held_notice);
    wait_held(&limiter, ProviderId::Tcp30k, 1);

    set(&limiter, Switch::Instance, false);
    expect(&events, |n| {
        *n == Notice::Error(NetError::Os {
            call: "WinDivertSend",
            code: 1232,
        })
    });
    assert!(fake.state().sent.is_empty());
    fake.wait_live(ProviderId::Tcp30k, &[Mode::Divert]);

    limiter.stop();
    let state = fake.state();
    assert_eq!(state.open, state.closed);
}

#[test]
fn an_open_failure_leaves_no_handle_and_spares_other_providers() {
    let (limiter, fake, events) = start();
    fake.state().open_errors.push_back(NetError::DriverBlocked);
    enable(&limiter, ModuleId::Pve, true);
    expect(&events, |n| *n == Notice::Error(NetError::DriverBlocked));
    expect(&events, |n| {
        *n == Notice::Engine(Event::ModuleEnabled {
            module: ModuleId::Pve,
            on: false,
        })
    });
    assert_eq!(fake.handles(), (0, 0));

    enable(&limiter, ModuleId::Instance, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    assert_eq!(fake.handles(), (1, 0));
    fake.inject(tcp(30_000, 1000));
    expect(&events, |n| {
        matches!(n, Notice::Engine(Event::Packet { .. }))
    });
    limiter.stop();
    assert_eq!(fake.handles(), (1, 1));
}

#[test]
fn a_handle_that_fails_for_good_turns_the_switches_off() {
    let (limiter, fake, events) = start();
    enable(&limiter, ModuleId::Pve, true);
    set(&limiter, Switch::PveInbound, true);
    expect(&events, |n| switched(n, Switch::PveInbound, true));
    {
        let mut state = fake.state();
        // As many as one handle is allowed.
        state.recv_errors = 11;
        state.open_errors.push_back(NetError::DriverBlocked);
    }
    fake.changed.notify_all();
    expect(&events, |n| *n == Notice::Error(NetError::DriverBlocked));
    expect(&events, |n| switched(n, Switch::PveInbound, false));

    enable(&limiter, ModuleId::Pve, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    fake.inject(udp(3074, 1));
    expect(&events, |n| {
        matches!(n, Notice::Engine(Event::Packet { .. }))
    });
    assert!(fake.state().sent.is_empty());
}
