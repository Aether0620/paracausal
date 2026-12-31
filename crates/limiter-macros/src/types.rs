//! Events, actions and the [`Macro`] trait.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::grid::{SlotSearch, SlotsSeen};
use crate::guns::{GunSearch, GunsSeen};
use crate::image::{ImageArea, ScreenImage};

/// Upper limit for any single wait, whatever the settings say.
pub const MAX_WAIT: Duration = Duration::from_secs(60 * 60);

/// `now + wait`, with the wait capped at [`MAX_WAIT`].
pub(crate) fn after(now: Instant, wait: Duration) -> Instant {
    now + wait.min(MAX_WAIT)
}

/// A traffic group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Port {
    /// UDP 3074, the other players in the activity.
    P3074,
    /// UDP 27015-27200, player connections.
    P27K,
    /// TCP 30000-30009, the activity's instance server.
    P30K,
    /// TCP 7500-7509, inventory, loot and equips.
    P7500,
}

/// Direction as seen from this PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Direction {
    /// Incoming (DL).
    Down,
    /// Outgoing (UL).
    Up,
}

/// A network switch the app can turn on or off.
///
/// Clean-up restores modules in this order: blocks, slows, buffering, keepalives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Module {
    /// Block a port. `Block(P7500, Down)` is the "7500" module and
    /// `Block(P30K, Down)` is "30K".
    Block(Port, Direction),
    /// Slow a port. Turning it off must let the delayed packets drain.
    Slow(Port, Direction),
    /// Keep blocked packets for replay; off means they are dropped.
    Buffering(Port),
    /// The 30K hold of Load Manipulation: each packet comes some seconds late.
    /// Packets that wait when it is turned off still leave at their own time. It
    /// is separate from the 30K block, so that neither ends the other.
    LoadHold,
    /// Let 30K's keepalive packets through [`Module::LoadHold`].
    PassKeepalives,
}

/// Mouse buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MouseButton {
    /// Left button.
    Left,
    /// Right button.
    Right,
    /// Middle button.
    Middle,
    /// Side button 1 (Mouse 4).
    X1,
    /// Side button 2 (Mouse 5).
    X2,
}

/// A key (Windows virtual-key code) or mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    /// Virtual-key code.
    Key(u16),
    /// Mouse button.
    Mouse(MouseButton),
}

/// A position in virtual screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Point {
    /// Horizontal position.
    pub x: i32,
    /// Vertical position.
    pub y: i32,
}

/// A colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// Largest difference in any one channel.
    pub fn difference(self, other: Rgb) -> u8 {
        self.r
            .abs_diff(other.r)
            .max(self.g.abs_diff(other.g))
            .max(self.b.abs_diff(other.b))
    }

    /// Whether it counts as white in [`SampleArea::SlotBorder`].
    pub fn is_white(self) -> bool {
        self.r.min(self.g).min(self.b) >= 180
    }

    /// Perceived brightness, 0 to 255.
    pub fn brightness(self) -> u8 {
        let sum = 299 * u32::from(self.r) + 587 * u32::from(self.g) + 114 * u32::from(self.b);
        u8::try_from(sum / 1000).unwrap_or(u8::MAX)
    }

    /// Whether it counts as the open inventory in [`SampleArea::Inventory`]: a
    /// dark grey.
    pub fn is_inventory_grey(self) -> bool {
        let darkest = self.r.min(self.g).min(self.b);
        (34..=92).contains(&self.peak()) && self.peak() - darkest < 25
    }

    /// The brightest channel. Zero only for pure black.
    pub fn peak(self) -> u8 {
        self.r.max(self.g).max(self.b)
    }
}

/// What a pixel request should read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleArea {
    /// One pixel.
    Pixel(Point),
    /// Average colour over the game window.
    GameWindow,
    /// The outline around a loadout slot. Read [`SampleArea::points`], count the
    /// ones that are [`Rgb::is_white`] and answer with [`Event::BorderSample`].
    SlotBorder(Point),
    /// Average colour of [`SampleArea::points`] inside a loadout slot.
    SlotCenter(Point),
    /// The bar at the bottom of the open inventory. Read
    /// [`SampleArea::inventory_points`], count the ones that are
    /// [`Rgb::is_inventory_grey`] and answer with [`Event::BorderSample`].
    Inventory,
}

impl SampleArea {
    /// The pixels to read, in the layout BobLimt uses. Distances scale with the
    /// height of the screen. Empty for `GameWindow` and `Inventory`; some can be
    /// off-screen.
    pub fn points(self, screen_height: i32) -> Vec<Point> {
        let scaled = |pixels: i32| screen_height.clamp(1, 1 << 16) * pixels / 1080;
        let mut points = Vec::new();
        match self {
            SampleArea::Pixel(point) => points.push(point),
            SampleArea::GameWindow | SampleArea::Inventory => {}
            SampleArea::SlotBorder(Point { x, y }) => {
                for size in [28, 32, 36, 40, 44, 48] {
                    let half = scaled(size);
                    for offset in steps(half, half / 4) {
                        points.extend(
                            [
                                (x.saturating_add(offset), y.saturating_sub(half)),
                                (x.saturating_add(offset), y.saturating_add(half)),
                                (x.saturating_sub(half), y.saturating_add(offset)),
                                (x.saturating_add(half), y.saturating_add(offset)),
                            ]
                            .map(|(x, y)| Point { x, y }),
                        );
                    }
                }
            }
            SampleArea::SlotCenter(Point { x, y }) => {
                let half = scaled(18).max(4);
                for down in steps(half, half / 3) {
                    points.extend(steps(half, half / 3).map(|right| Point {
                        x: x.saturating_add(right),
                        y: y.saturating_add(down),
                    }));
                }
            }
        }
        points
    }

    /// The pixels to read for [`SampleArea::Inventory`] on a primary screen of
    /// this size.
    pub fn inventory_points(width: i32, height: i32) -> [Point; 10] {
        let part = |size: i32, thousandths: i64| {
            i32::try_from(i64::from(size) * thousandths / 1000).unwrap_or(0)
        };
        std::array::from_fn(|index| Point {
            x: part(width, [100, 180, 260, 340, 420][index % 5]),
            y: part(height, [965, 982][index / 5]),
        })
    }
}

/// From `-half` to `half`.
fn steps(half: i32, step: i32) -> impl Iterator<Item = i32> {
    let step = usize::try_from(step).unwrap_or(1).max(1);
    (-half..=half).step_by(step)
}

/// Matches a packet by size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeMatch {
    /// Every packet.
    Any,
    /// Packets within `tolerance` bytes of `size`.
    Near {
        /// Target size in bytes.
        size: u32,
        /// Bytes above or below that still match; 0 is exact.
        tolerance: u32,
    },
}

impl SizeMatch {
    /// Whether a packet of this size matches.
    pub fn matches(self, packet: u32) -> bool {
        match self {
            SizeMatch::Any => true,
            SizeMatch::Near { size, tolerance } => packet.abs_diff(size) <= tolerance,
        }
    }
}

/// Something that happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A physical key or button went down or up. `cursor` is where the mouse
    /// was at that moment.
    Input {
        /// The key or button.
        input: Input,
        /// True for down, false for up.
        down: bool,
        /// Mouse position.
        cursor: Point,
    },
    /// Answer to [`Action::RequestSample`].
    PixelSample {
        /// The id from the request.
        id: u64,
        /// The colour read.
        color: Rgb,
    },
    /// Answer to a request for [`SampleArea::SlotBorder`] or
    /// [`SampleArea::Inventory`].
    BorderSample {
        /// The id from the request.
        id: u64,
        /// How many of the points are white, or inventory grey.
        white: u32,
    },
    /// Answer to [`Action::RequestImage`].
    Image {
        /// The id from the request.
        id: u64,
        /// What was on the screen.
        image: Arc<ScreenImage>,
    },
    /// The other answer to [`Action::RequestImage`]: the screen could not be
    /// read, or there is no game window. Also the answer to
    /// [`Action::SearchSlots`] if the search failed.
    ImageFailed {
        /// The id from the request.
        id: u64,
    },
    /// Answer to [`Action::SearchImage`].
    GunsSeen {
        /// The id from the request.
        id: u64,
        /// What [`GunSearch::run`] returned.
        seen: GunsSeen,
    },
    /// Answer to [`Action::SearchSlots`].
    SlotsSeen {
        /// The id from the request.
        id: u64,
        /// What [`SlotSearch::run`] returned.
        seen: SlotsSeen,
    },
    /// Something new on a 30K connection: the engine's event of the same name.
    /// Send it to every macro, running or not. A swap has to know the connection
    /// before it starts.
    Upload {
        /// The server.
        remote: SocketAddr,
        /// The port on this PC.
        local_port: u16,
        /// New bytes sent so far.
        sent: u64,
        /// How many of those the server has acknowledged.
        acknowledged: u64,
        /// False once the connection has ended.
        open: bool,
        /// Capture time.
        at: Instant,
    },
    /// The user moved the mouse. Physical movement only, in raw mouse counts, so
    /// without what a macro did. To put several movements in one event, add up
    /// their absolute values, so that back and forth do not cancel out.
    MouseMoved {
        /// Horizontal distance.
        dx: i32,
        /// Vertical distance.
        dy: i32,
    },
    /// A packet with payload was captured, whether or not it was then blocked.
    /// Leave out empty ACKs.
    Packet {
        /// Traffic group.
        port: Port,
        /// Direction.
        direction: Direction,
        /// Payload size in bytes.
        size: u32,
        /// Capture time.
        at: Instant,
    },
    /// A new instance server connection opened.
    NewInstance,
    /// The game gained (true) or lost (false) focus.
    Focus(bool),
    /// A loading screen started.
    LoadingStarted,
    /// A loading screen ended.
    LoadingEnded,
    /// A module was switched by someone other than this macro.
    Module {
        /// The module.
        module: Module,
        /// Its new state.
        on: bool,
    },
}

/// Sounds the app can play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    /// The configured tick sound.
    Tick,
}

/// Something the app must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Press and hold a key or button.
    Press(Input),
    /// Release a key or button.
    Release(Input),
    /// The same as [`Action::Press`], unless the user is holding the key or
    /// button already. Then do nothing, and also ignore the macro's
    /// [`Action::Release`] of it, so that it stays down for the user.
    PressIfUp(Input),
    /// Move the mouse.
    MoveMouse(Point),
    /// Move the mouse by a distance in raw mouse counts, as a mouse does. This is
    /// what turns the camera. Not in pixels, and not scaled in any way.
    MoveMouseBy {
        /// To the right.
        dx: i32,
        /// Down.
        dy: i32,
    },
    /// Press and release a button at the current position.
    Click(MouseButton),
    /// Read the screen and answer with [`Event::PixelSample`], or with
    /// [`Event::BorderSample`] for a slot border and the inventory.
    RequestSample {
        /// Id to send back.
        id: u64,
        /// What to read.
        area: SampleArea,
    },
    /// Copy a part of the game window and answer with [`Event::Image`] or
    /// [`Event::ImageFailed`]. Always answer, or the macro waits until it gives
    /// up.
    RequestImage {
        /// Id to send back.
        id: u64,
        /// The part. [`ImageArea::area`] gives the pixels.
        area: ImageArea,
    },
    /// Call [`GunSearch::run`] on a background thread, such as the one that reads
    /// the screen, and answer with [`Event::GunsSeen`]. It takes milliseconds of
    /// pure calculation, so never do it where packets or other macros wait.
    SearchImage {
        /// Id to send back.
        id: u64,
        /// The work.
        search: GunSearch,
    },
    /// Call [`SlotSearch::run`] on a background thread and answer with
    /// [`Event::SlotsSeen`], as with [`Action::SearchImage`]. It takes up to about
    /// half a second.
    SearchSlots {
        /// Id to send back.
        id: u64,
        /// The work.
        search: SlotSearch,
    },
    /// Bring the game to the front.
    FocusGame,
    /// Switch a module.
    SetModule {
        /// The module.
        module: Module,
        /// New state.
        on: bool,
    },
    /// Send every delayed or held packet for a port now, leaving modules as they are.
    FlushPort {
        /// Traffic group.
        port: Port,
        /// Direction.
        direction: Direction,
    },
    /// Send only the oldest held packet for a port. No current macro uses this.
    SendHeldPacket {
        /// Traffic group.
        port: Port,
        /// Direction.
        direction: Direction,
    },
    /// Suspend the game process.
    SuspendGame,
    /// Resume the game process.
    ResumeGame,
    /// Play a sound. No current macro uses this.
    PlaySound(Sound),
    /// Show status text.
    Status(String),
}

/// Why a macro stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndReason {
    /// Ran to the end.
    Completed,
    /// Stopped by the user.
    Cancelled,
    /// A time limit was reached.
    TimedOut,
    /// The game lost focus, or was not in front when it had to be.
    FocusLost,
    /// Settings are missing or invalid, so it did not start.
    NotConfigured,
}

/// Whether a macro is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunState {
    /// Never started.
    Idle,
    /// Running or armed.
    Running,
    /// Stopped.
    Ended(EndReason),
}

/// State plus text for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Current state.
    pub state: RunState,
    /// Text to show.
    pub text: String,
}

/// A macro or timer the app can drive.
///
/// Every method returns the actions to carry out now, in order.
pub trait Macro {
    /// Starts or arms the macro. Does nothing if it is already running.
    fn start(&mut self, now: Instant) -> Vec<Action>;
    /// Stops at once and undoes what the macro changed.
    fn cancel(&mut self, now: Instant) -> Vec<Action>;
    /// Handles an event.
    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action>;
    /// Does whatever is due at `now`.
    fn poll(&mut self, now: Instant) -> Vec<Action>;
    /// When `poll` next has work to do.
    fn next_deadline(&self) -> Option<Instant>;
    /// Current state and text.
    fn status(&self) -> Status;
}
