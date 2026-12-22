//! Menu bar icon, so that closing the window leaves Relay running.

/// What the tray and the overlays show. The app sends it when it changes.
#[derive(Clone, Default, PartialEq)]
pub struct Status {
    /// One line per device: name, battery and state.
    pub devices: Vec<String>,
    /// The system mute of the headset microphone, when it can be changed.
    pub muted: Option<bool>,
    /// DPI values offered in the menu.
    pub dpi: Vec<u16>,
    pub current_dpi: Option<u16>,
    /// A newer release that can be installed.
    pub update: Option<String>,
    pub show_buttons: bool,
}

/// The icon beside what the on-screen overlay says.
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub enum Glyph {
    Mouse,
    Headset,
    Mic,
    MicOff,
}

/// The overlay `elapsed` milliseconds after it was asked for: how visible it is
/// (0..=1) and how far below its resting place (1..=0), or `None` once gone.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn envelope(elapsed: u32, enter: u32, hold: u32, leave: u32) -> Option<(f32, f32)> {
    let visible = if elapsed < enter {
        // Ease out: quick at first, settling at the end.
        1. - (1. - elapsed as f32 / enter as f32).powi(3)
    } else if elapsed < enter + hold {
        1.
    } else if elapsed < enter + hold + leave {
        1. - ((elapsed - enter - hold) as f32 / leave as f32).powi(3)
    } else {
        return None;
    };
    Some((visible, 1. - visible))
}

impl Status {
    /// What hovering the icon says.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn tooltip(&self) -> String {
        if self.devices.is_empty() {
            "Relay".into()
        } else {
            self.devices.join("\n")
        }
    }
}

/// Something picked from the tray menu.
#[derive(Debug)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub enum Command {
    Mute(bool),
    Dpi(u16),
    InstallUpdate,
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::{
        AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
        runtime::AnyObject, sel,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem, NSStatusBar,
        NSVariableStatusItemLength,
    };
    use objc2_foundation::{NSData, NSObject, NSSize, ns_string};

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and `Target` has no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RelayTrayTarget"]
        struct Target;

        impl Target {
            #[unsafe(method(openRelay:))]
            fn open_relay(&self, _sender: Option<&AnyObject>) {
                show();
            }
        }
    );

    pub fn show() {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            app.unhide(None);
            #[allow(deprecated)] // `activate` needs macOS 14.
            app.activateIgnoringOtherApps(true);
            // A window created hidden at login has never been on screen.
            for window in app.windows() {
                if window.canBecomeMainWindow() {
                    window.makeKeyAndOrderFront(None);
                }
            }
        }
    }

    impl Target {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(());
            // SAFETY: plain `-[NSObject init]`.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Adds the menu bar icon. Returns false if that isn't possible here.
    pub fn install() -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let Some(button) = item.button(mtm) else {
            return false;
        };
        let png = NSData::with_bytes(include_bytes!("../assets/menubar.png"));
        match NSImage::initWithData(NSImage::alloc(), &png) {
            Some(image) => {
                image.setSize(NSSize::new(18., 18.));
                image.setTemplate(true);
                button.setImage(Some(&image));
            }
            None => button.setTitle(ns_string!("Relay")),
        }

        let target = Target::new(mtm);
        let menu = NSMenu::new(mtm);
        // SAFETY: both selectors take one sender argument; `openRelay:` is
        // implemented by `target`, `terminate:` by the application.
        unsafe {
            let open = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Open Relay"),
                Some(sel!(openRelay:)),
                ns_string!(""),
            );
            open.setTarget(Some(&target));
            menu.addItem(&open);
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let quit = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Quit Relay"),
                Some(sel!(terminate:)),
                ns_string!(""),
            );
            menu.addItem(&quit);
        }
        item.setMenu(Some(&menu));

        // Both live as long as the app; menu items don't retain their target.
        std::mem::forget(target);
        std::mem::forget(item);
        true
    }

    /// Takes the window and the Dock icon off screen; the menu bar icon stays.
    pub fn hide() {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            app.hide(None);
        }
    }

    pub fn hidden() -> bool {
        MainThreadMarker::new().is_some_and(|mtm| NSApplication::sharedApplication(mtm).isHidden())
    }

    /// Through `osascript`, which needs no signed bundle or permission prompt
    /// of Relay's own. The text goes in as arguments, never as script.
    pub fn notify(title: &str, body: &str) {
        let child = std::process::Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run a",
                "-e",
                "display notification (item 2 of a) with title (item 1 of a)",
                "-e",
                "end run",
                title,
                body,
            ])
            .spawn();
        if let Ok(mut child) = child {
            std::thread::spawn(move || child.wait());
        }
    }

    // The overlays and the richer menu are Windows only.
    pub fn set_status(_: &super::Status) {}
    pub fn flash(_: super::Glyph, _: &str) {}
    pub fn commands() -> Vec<super::Command> {
        Vec::new()
    }
}

#[cfg(target_os = "windows")]
#[path = "tray_windows.rs"]
mod imp;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    pub fn install() -> bool {
        false
    }
    pub fn hide() {}
    pub fn show() {}
    pub fn hidden() -> bool {
        false
    }
    pub fn notify(_: &str, _: &str) {}
    pub fn set_status(_: &super::Status) {}
    pub fn flash(_: super::Glyph, _: &str) {}
    pub fn commands() -> Vec<super::Command> {
        Vec::new()
    }
}

pub use imp::{commands, flash, hidden, hide, install, notify, set_status, show};

#[cfg(not(target_os = "windows"))]
pub fn should_quit() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub use imp::should_quit;

#[cfg(test)]
mod tests {
    use super::envelope;

    #[test]
    fn the_overlay_comes_in_rests_and_leaves() {
        let at = |ms| envelope(ms, 100, 1000, 200);
        assert_eq!(at(0), Some((0., 1.)));
        assert!(at(50).is_some_and(|(visible, _)| visible > 0.5 && visible < 1.));
        assert_eq!(at(500), Some((1., 0.)));
        assert!(at(1200).is_some_and(|(visible, _)| visible > 0. && visible < 1.));
        assert_eq!(at(1300), None);
    }
}
