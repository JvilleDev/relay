//! Windows notification-area integration, hosted on its own message loop.
use std::{
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};

static HIDDEN: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);
const CALLBACK: u32 = WM_APP + 42;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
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
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == CALLBACK {
        match l as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => unsafe { open() },
            WM_RBUTTONUP => unsafe {
                let menu = CreatePopupMenu();
                if !menu.is_null() {
                    AppendMenuW(menu, MF_STRING, 1, wide("Open Relay").as_ptr());
                    AppendMenuW(menu, MF_STRING, 2, wide("Quit Relay").as_ptr());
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
                    );
                    DestroyMenu(menu);
                    if choice == 1 {
                        open();
                    } else if choice == 2 {
                        QUIT.store(true, Ordering::Release);
                    }
                }
            },
            _ => {}
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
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
        let mut icon = NOTIFYICONDATAW::default();
        icon.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        icon.hWnd = hwnd;
        icon.uID = 1;
        icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        icon.uCallbackMessage = CALLBACK;
        // Resource 1 is Relay's icon (assets/relay.rc).
        icon.hIcon = LoadIconW(instance, 1 as _);
        let tip = wide("Relay");
        icon.szTip[..tip.len()].copy_from_slice(&tip);
        if Shell_NotifyIconW(NIM_ADD, &icon) == 0 {
            let _ = tx.send(false);
            DestroyWindow(hwnd);
            return;
        }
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
