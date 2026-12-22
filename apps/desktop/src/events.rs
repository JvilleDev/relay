//! What is worth telling the user about, worked out from successive device lists.

use relay_core::{Connection, Peripheral, PeripheralKind};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// A device must stay unreachable this long before it is announced: wireless
/// devices drop out for a moment on their own.
const OFFLINE_AFTER: Duration = Duration::from_secs(8);
const LOW: u8 = 20;
const CRITICAL: u8 = 10;
/// Above this the warnings are armed again; the gap absorbs a jittery estimate.
const REARM: u8 = 25;

#[derive(Debug, PartialEq)]
pub enum Kind {
    Connection,
    Battery,
}

#[derive(Debug)]
pub struct Notice {
    pub kind: Kind,
    pub device: PeripheralKind,
    pub title: String,
    pub body: String,
}

struct Seen {
    /// What the user was last told, or what was found at startup.
    online: bool,
    lost_at: Option<Instant>,
    /// 0 none, 1 warned low, 2 warned critical.
    warned: u8,
}

#[derive(Default)]
pub struct Watcher {
    seen: HashMap<String, Seen>,
    primed: bool,
}

impl Watcher {
    /// The device is known to be off, so the next observation says so without
    /// waiting out a dropout.
    pub fn confirm_lost(&mut self, id: &str, now: Instant) {
        if let Some(seen) = self.seen.get_mut(id) {
            seen.lost_at = now.checked_sub(OFFLINE_AFTER);
        }
    }

    /// Call with the current list, once a first scan has finished. Devices
    /// found by that first call are not announced.
    pub fn observe(&mut self, devices: &[Peripheral], now: Instant) -> Vec<Notice> {
        let mut notices = Vec::new();
        for device in devices {
            let online = device.connection == Connection::Online;
            let primed = self.primed;
            let seen = self.seen.entry(device.id.clone()).or_insert_with(|| Seen {
                online: online && !primed,
                lost_at: None,
                warned: 0,
            });
            let name = &device.name;
            let mut connection = |body: String, title: String| {
                notices.push(Notice {
                    kind: Kind::Connection,
                    device: device.kind.clone(),
                    title,
                    body,
                })
            };
            if online {
                seen.lost_at = None;
                if !seen.online {
                    seen.online = true;
                    let body = match device.battery_percent {
                        Some(percent) => format!("Battery {percent}%"),
                        None => "Ready to use".into(),
                    };
                    connection(body, format!("{name} connected"));
                }
            } else if seen.online
                && now.duration_since(*seen.lost_at.get_or_insert(now)) >= OFFLINE_AFTER
            {
                seen.online = false;
                connection(
                    "Turned off, asleep or unplugged".into(),
                    format!("{name} disconnected"),
                );
            }

            let Some(percent) = device.battery_percent.filter(|_| online) else {
                continue;
            };
            if device.charging == Some(true) || percent >= REARM {
                seen.warned = 0;
                continue;
            }
            let level = match percent {
                0..=CRITICAL => 2,
                _ if percent <= LOW => 1,
                _ => 0,
            };
            if level > seen.warned {
                seen.warned = level;
                let estimate = if device.battery_estimated { "~" } else { "" };
                notices.push(Notice {
                    kind: Kind::Battery,
                    device: device.kind.clone(),
                    title: format!(
                        "{name} battery {}",
                        if level == 2 { "critical" } else { "low" }
                    ),
                    body: format!("{estimate}{percent}% left"),
                });
            }
        }
        self.primed = true;
        notices
    }
}

/// Whether the overlay should announce the microphone: `Some(muted)` when it
/// changes, or when it is first seen already muted. `now` is `None` while it
/// cannot be told, which keeps what was last known unless `gone`.
pub fn mic_change(last: &mut Option<bool>, now: Option<bool>, gone: bool) -> Option<bool> {
    if gone {
        *last = None;
        return None;
    }
    let muted = now?;
    let news = last.map_or(muted, |before| before != muted);
    *last = Some(muted);
    news.then_some(muted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use relay_core::PeripheralKind;

    fn mouse(connection: Connection, percent: Option<u8>) -> Peripheral {
        Peripheral {
            id: "m".into(),
            name: "G305".into(),
            kind: PeripheralKind::Mouse,
            connection,
            battery_percent: percent,
            battery_estimated: false,
            voltage_mv: None,
            charging: None,
            interfaces: Vec::new(),
            status_error: None,
        }
    }

    fn titles(notices: Vec<Notice>) -> Vec<String> {
        notices.into_iter().map(|n| n.title).collect()
    }

    #[test]
    fn muting_and_coming_back_are_both_announced() {
        let mut last = None;
        let mut at = |now, gone| mic_change(&mut last, now, gone);
        assert_eq!(at(Some(false), false), None);
        assert_eq!(at(Some(true), false), Some(true));
        assert_eq!(at(None, false), None);
        assert_eq!(at(Some(true), false), None);
        assert_eq!(at(Some(false), false), Some(false));
        assert_eq!(at(None, true), None);
        assert_eq!(at(Some(true), false), Some(true));
    }

    #[test]
    fn startup_is_silent_and_a_short_dropout_is_ignored() {
        let mut watcher = Watcher::default();
        let start = Instant::now();
        let online = [mouse(Connection::Online, Some(90))];
        let lost = [mouse(Connection::Unknown, None)];
        assert!(watcher.observe(&online, start).is_empty());
        assert!(watcher.observe(&lost, start).is_empty());
        assert!(watcher.observe(&online, start).is_empty());
        assert!(watcher.observe(&lost, start).is_empty());
        assert_eq!(
            titles(watcher.observe(&lost, start + OFFLINE_AFTER)),
            ["G305 disconnected"]
        );
        assert_eq!(
            titles(watcher.observe(&online, start + OFFLINE_AFTER)),
            ["G305 connected"]
        );
    }

    #[test]
    fn a_confirmed_switch_off_is_announced_at_once() {
        let mut watcher = Watcher::default();
        let now = Instant::now();
        watcher.observe(&[mouse(Connection::Online, None)], now);
        watcher.confirm_lost("m", now);
        assert_eq!(
            titles(watcher.observe(&[mouse(Connection::Unknown, None)], now)),
            ["G305 disconnected"]
        );
    }

    #[test]
    fn each_battery_warning_comes_once_until_recharged() {
        let mut watcher = Watcher::default();
        let now = Instant::now();
        let mut at = |p| titles(watcher.observe(&[mouse(Connection::Online, Some(p))], now));
        assert!(at(50).is_empty());
        assert_eq!(at(20), ["G305 battery low"]);
        assert!(at(21).is_empty());
        assert!(at(20).is_empty());
        assert_eq!(at(9), ["G305 battery critical"]);
        assert!(at(90).is_empty());
        assert_eq!(at(15), ["G305 battery low"]);
    }
}
