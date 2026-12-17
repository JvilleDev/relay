//! Hold the lock for the lifetime of the UI. A manual second launch signals
//! the owner, even if its window hasn't been created yet.
use std::io;

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId,
        },
    };

    pub struct Instance(OwnedHandle);

    impl Instance {
        pub fn acquire(hidden: bool) -> io::Result<Option<Self>> {
            Self::named(r"Local\dev.jville.relay", hidden)
        }

        pub(super) fn named(name: &str, hidden: bool) -> io::Result<Option<Self>> {
            let name: Vec<_> = name.encode_utf16().chain([0]).collect();
            // A named auto-reset event is both the session lock and a pending
            // reopen request. Windows destroys it when the last handle closes.
            unsafe {
                let handle = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let existing = GetLastError() == ERROR_ALREADY_EXISTS;
                let instance = Self(OwnedHandle::from_raw_handle(handle));
                if !existing {
                    return Ok(Some(instance));
                }
                if !hidden {
                    let tray =
                        FindWindowW(windows_sys::w!("RelayNotificationWindow"), std::ptr::null());
                    let mut pid = 0;
                    if !tray.is_null() && GetWindowThreadProcessId(tray, &mut pid) != 0 {
                        AllowSetForegroundWindow(pid);
                    }
                    if SetEvent(handle) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(None)
            }
        }

        pub fn take_reopen(&self) -> bool {
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use std::fs::{File, TryLockError};
    use std::sync::atomic::{AtomicBool, Ordering};

    static REOPEN: AtomicBool = AtomicBool::new(false);

    // Launch Services may reopen the bundle without starting a second process.
    #[cfg(target_os = "macos")]
    pub fn request_reopen() {
        REOPEN.store(true, Ordering::Relaxed);
    }

    pub struct Instance(File);

    impl Instance {
        pub fn acquire(hidden: bool) -> io::Result<Option<Self>> {
            let dir =
                crate::settings::directory().ok_or_else(|| io::Error::other("Missing HOME"))?;
            std::fs::create_dir_all(&dir)?;
            Self::named(dir.join("instance.lock"), hidden)
        }

        pub(super) fn named(
            path: impl AsRef<std::path::Path>,
            hidden: bool,
        ) -> io::Result<Option<Self>> {
            // Never unlink the file: concurrent launches must lock the same inode.
            // The advisory lock determines ownership. Length is just a one-bit
            // signal so repeated launches coalesce without accumulating data.
            let file = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            match file.try_lock() {
                Ok(()) => {
                    file.set_len(0)?;
                    Ok(Some(Self(file)))
                }
                Err(TryLockError::WouldBlock) => {
                    if !hidden {
                        file.set_len(1)?;
                    }
                    Ok(None)
                }
                Err(TryLockError::Error(error)) => Err(error),
            }
        }

        pub fn take_reopen(&self) -> bool {
            let pending =
                self.0.metadata().is_ok_and(|meta| meta.len() != 0) && self.0.set_len(0).is_ok();
            REOPEN.swap(false, Ordering::Relaxed) || pending
        }
    }
}

pub use platform::*;

#[test]
fn exclusive_until_exit_and_only_manual_launch_reopens() {
    #[cfg(windows)]
    let name = format!(r"Local\relay-test-{}", std::process::id());
    #[cfg(not(windows))]
    let name = std::env::temp_dir().join(format!("relay-test-{}.lock", std::process::id()));
    let owner = Instance::named(&name, true).unwrap().unwrap();
    assert!(Instance::named(&name, true).unwrap().is_none());
    assert!(!owner.take_reopen());
    assert!(Instance::named(&name, false).unwrap().is_none());
    assert!(owner.take_reopen());
    assert!(!owner.take_reopen());
    drop(owner);
    assert!(Instance::named(&name, false).unwrap().is_some());
    #[cfg(not(windows))]
    std::fs::remove_file(name).unwrap();
}
