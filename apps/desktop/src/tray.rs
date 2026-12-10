//! Menu bar icon, so that closing the window leaves Relay running.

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
                let app = NSApplication::sharedApplication(self.mtm());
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
    );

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
    pub fn hidden() -> bool {
        false
    }
}

pub use imp::{hidden, hide, install};

#[cfg(not(target_os = "windows"))]
pub fn should_quit() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub use imp::should_quit;
