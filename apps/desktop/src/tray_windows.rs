//! Windows notification-area integration, hosted on its own message loop.
//! The same thread owns the on-screen overlays and watches the mouse buttons.
use super::{Command, Glyph, Status};
use std::{
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicPtr, Ordering},
        mpsc,
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_LARGE_ICON, NIIF_RESPECT_QUIET_TIME,
            NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};

#[path = "overlay_windows.rs"]
mod overlay;

static HIDDEN: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);
static TRAY: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(ptr::null_mut());
static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static NOTICES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static COMMANDS: Mutex<Vec<Command>> = Mutex::new(Vec::new());

const CALLBACK: u32 = WM_APP + 42;
const WAKE: u32 = WM_APP + 43;
/// `NIN_BALLOONUSERCLICK`: the user clicked a notification.
const BALLOON_CLICK: u32 = WM_USER + 5;
const OPEN: usize = 1;
const QUIT_ITEM: usize = 2;
const MUTE: usize = 3;
const UPDATE: usize = 4;
/// DPI entries are numbered from here, in the order shown.
const DPI: usize = 100;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
/// Copy into a fixed, zero-terminated field, cutting what does not fit.
fn fill(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    let mut end = 0;
    for (slot, unit) in field.iter_mut().zip(text.encode_utf16().take(room)) {
        *slot = unit;
        end += 1;
    }
    field[end] = 0;
}
fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// Have the tray thread look at what was just stored for it.
fn wake() {
    let window = TRAY.load(Ordering::Acquire);
    if !window.is_null() {
        unsafe {
            PostMessageW(window, WAKE, 0, 0);
        }
    }
}

unsafe fn app_window() -> HWND {
    let window = unsafe { FindWindowW(ptr::null(), wide("Relay").as_ptr()) };
    let mut pid = 0;
    if !window.is_null() {
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
        }
    }
    if pid == std::process::id() {
        window
    } else {
        ptr::null_mut()
    }
}
unsafe fn open() {
    let window = unsafe { app_window() };
    if !window.is_null() {
        unsafe {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
        HIDDEN.store(false, Ordering::Release);
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

/// Bring the icon, its tooltip and the overlays up to date.
unsafe fn refresh(hwnd: HWND) {
    let status = locked(&STATUS).clone().unwrap_or_default();
    let mut tip = icon_data(hwnd);
    tip.uFlags = NIF_TIP;
    fill(&mut tip.szTip, &status.tooltip());
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &tip);
    }
    for (title, body) in std::mem::take(&mut *locked(&NOTICES)) {
        let mut balloon = icon_data(hwnd);
        balloon.uFlags = NIF_INFO;
        balloon.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
        balloon.hBalloonIcon = unsafe { relay_icon() };
        fill(&mut balloon.szInfoTitle, &title);
        fill(&mut balloon.szInfo, &body);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &balloon);
        }
    }
    unsafe { overlay::apply(hwnd, &status) };
}

unsafe fn item(menu: HMENU, flags: u32, id: usize, text: &str) {
    // A single & would underline the next letter.
    unsafe {
        AppendMenuW(menu, flags, id, wide(&text.replace('&', "&&")).as_ptr());
    }
}

unsafe fn context_menu(hwnd: HWND) {
    let status = locked(&STATUS).clone().unwrap_or_default();
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        if status.devices.is_empty() {
            item(menu, MF_STRING | MF_GRAYED, 0, "No devices found");
        }
        for line in &status.devices {
            item(menu, MF_STRING | MF_GRAYED, 0, line);
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        if let Some(muted) = status.muted {
            let checked = if muted { MF_CHECKED } else { 0 };
            item(
                menu,
                MF_STRING | checked,
                MUTE,
                "Mute microphone in Windows",
            );
        }
        if !status.dpi.is_empty() {
            let stages = CreatePopupMenu();
            if !stages.is_null() {
                for (index, &dpi) in status.dpi.iter().enumerate() {
                    let checked = if status.current_dpi == Some(dpi) {
                        MF_CHECKED
                    } else {
                        0
                    };
                    item(stages, MF_STRING | checked, DPI + index, &format!("{dpi}"));
                }
                // The parent menu owns the submenu and destroys it.
                item(menu, MF_POPUP, stages as usize, "Mouse DPI");
            }
        }
        if let Some(tag) = &status.update {
            item(menu, MF_STRING, UPDATE, &format!("Update to {tag}"));
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        item(menu, MF_STRING, OPEN, "Open Relay");
        item(menu, MF_STRING, QUIT_ITEM, "Quit Relay");
        SetMenuDefaultItem(menu, OPEN as u32, 0);

        let mut point = POINT::default();
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            ptr::null(),
        ) as usize;
        DestroyMenu(menu);
        let command = match choice {
            OPEN => {
                open();
                None
            }
            QUIT_ITEM => {
                QUIT.store(true, Ordering::Release);
                None
            }
            MUTE => status.muted.map(|muted| Command::Mute(!muted)),
            UPDATE => Some(Command::InstallUpdate),
            id if id >= DPI => status.dpi.get(id - DPI).map(|&dpi| Command::Dpi(dpi)),
            _ => None,
        };
        if let Some(command) = command {
            locked(&COMMANDS).push(command);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == CALLBACK {
        match l as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK | BALLOON_CLICK => unsafe { open() },
            WM_RBUTTONUP => unsafe { context_menu(hwnd) },
            _ => {}
        }
        return 0;
    }
    if msg == WAKE {
        unsafe { refresh(hwnd) };
        return 0;
    }
    if msg == WM_INPUT {
        unsafe { overlay::input(l) };
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

// LoadIconW shares the system-sized icon for the lifetime of the process.
unsafe fn relay_icon() -> HICON {
    unsafe { LoadIconW(GetModuleHandleW(ptr::null()), 1 as _) }
}

pub fn install() -> bool {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let class = wide("RelayNotificationWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            let _ = tx.send(false);
            return;
        }
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        );
        if hwnd.is_null() {
            let _ = tx.send(false);
            return;
        }
        let mut icon = icon_data(hwnd);
        icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        icon.uCallbackMessage = CALLBACK;
        icon.hIcon = relay_icon();
        fill(&mut icon.szTip, "Relay");
        if Shell_NotifyIconW(NIM_ADD, &icon) == 0 {
            let _ = tx.send(false);
            DestroyWindow(hwnd);
            return;
        }
        overlay::create(instance);
        TRAY.store(hwnd, Ordering::Release);
        if tx.send(true).is_ok() {
            let mut message = MSG::default();
            while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Shell_NotifyIconW(NIM_DELETE, &icon);
        DestroyWindow(hwnd);
    });
    rx.recv().unwrap_or(false)
}
pub fn show() {
    unsafe { open() }
}
pub fn hide() {
    unsafe {
        let window = app_window();
        if !window.is_null() {
            ShowWindow(window, SW_HIDE);
            HIDDEN.store(true, Ordering::Release);
        }
    }
}
pub fn hidden() -> bool {
    HIDDEN.load(Ordering::Acquire)
}
pub fn should_quit() -> bool {
    QUIT.load(Ordering::Acquire)
}
pub fn set_status(status: &Status) {
    *locked(&STATUS) = Some(status.clone());
    wake();
}
pub fn notify(title: &str, body: &str) {
    locked(&NOTICES).push((title.to_owned(), body.to_owned()));
    wake();
}
pub fn flash(glyph: Glyph, text: &str) {
    overlay::queue(glyph, text);
    wake();
}
pub fn commands() -> Vec<Command> {
    std::mem::take(&mut *locked(&COMMANDS))
}
