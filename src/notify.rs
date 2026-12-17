//! Notifications: what trex tells you when you are looking elsewhere.
//!
//! They are shown by Rex, in every app connected to this machine's server,
//! so one from a thread on another machine reaches the one you sit at. The
//! `[notify]` section of the config turns each kind off.

use crate::config::{Config, Notify};
use crate::rex;
use crate::store::Thread;

/// Shows `body` under the thread's title, when `wanted` says so for the
/// config as it is now. A notification that cannot be shown is not an
/// error worth stopping for.
pub fn thread(thread: &Thread, wanted: fn(&Notify) -> bool, body: &str) {
    let Ok(config) = Config::load() else {
        return;
    };
    if !wanted(&config.notify) {
        return;
    }
    let title = format!("{} ({})", thread.title, thread.id());
    if let Err(err) = rex::notify(thread.rex_session.as_deref(), &title, body) {
        eprintln!("trex: cannot notify: {err:#}");
    }
}
