//! The one place for transient messages.
//!
//! Text that appears and disappears inside a page moves everything around it.
//! Anything the app wants to say about a moment (a failed write, a missing
//! device, an update that could not be checked) goes through here and shows as
//! a toast that floats over the layout instead.
//!
//! Code that only has `&mut Relay` cannot reach the window, so messages queue
//! up and `flush` hands them over on the next render.

use gpui_kit::component::{WindowExt, notification::Notification};
use gpui_kit::*;
use std::collections::HashMap;

struct Toast;

#[derive(Default)]
pub struct Toasts {
    /// Last message shown per key, so a condition that persists is announced
    /// once rather than on every refresh.
    active: HashMap<String, String>,
    queue: Vec<Notification>,
}

impl Toasts {
    /// Declare what `key` currently has to say. A new message is toasted once;
    /// the same message again is ignored; `None` re-arms the key.
    pub fn sync(&mut self, key: impl Into<String>, message: Option<&str>) {
        let key = key.into();
        match message {
            Some(message) => {
                if self.active.get(&key).map(String::as_str) == Some(message) {
                    return;
                }
                self.active.insert(key.clone(), message.to_string());
                self.queue
                    .push(with_key(Notification::error(message), &key));
            }
            None => {
                self.active.remove(&key);
            }
        }
    }

    pub fn info(&mut self, key: &str, message: &str) {
        self.queue.push(with_key(Notification::info(message), key));
    }

    /// A one-off confirmation.
    pub fn success(&mut self, key: &str, message: impl Into<SharedString>) {
        self.queue
            .push(with_key(Notification::success(message), key));
    }

    /// Show everything queued. Notifications sharing a key replace each other,
    /// so a burst of the same failure never stacks.
    pub fn flush(&mut self, window: &mut Window, cx: &mut App) {
        for notification in self.queue.drain(..) {
            window.push_notification(notification, cx);
        }
    }
}

fn with_key(notification: Notification, key: &str) -> Notification {
    notification.id1::<Toast>(SharedString::from(key.to_string()))
}
