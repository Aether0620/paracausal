//! Looks up the user's current activity, fireteam and recent runs at Bungie.
//!
//! Optional, and only with the user's own API key: without one nothing is looked
//! up. The only exception are Bungie's pictures of two guns, which are files that
//! anyone can fetch, see [`load_gun_icons`]. The report of a run is only asked for
//! when the user opens it. Lookups only, over HTTPS, and to `www.bungie.net` alone.
//! Only the reports of runs can come from `stats.bungie.net` instead, see [`Host`].
//!
//! - [`Tracker`] decides what to ask and when. One request per step.
//! - [`Transport`] sends a request. [`WinHttp`] is the real one.
//! - [`Worker`] runs a tracker on a thread of its own.
//!
//! No error or debug output contains the key.

mod api;
mod http;
mod icons;
mod tracker;
mod worker;

pub use api::{parse_key, parse_name, Host, Method, Request, Response, Transport, Unreachable};
pub use http::WinHttp;
pub use icons::{load_gun_icons, GunLook, IconTransport, GUN_LOOKS};
pub use tracker::{Now, Tracker};
pub use worker::{Command, Worker};
