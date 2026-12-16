//! Two small click-through windows drawn over everything else: a passing one for
//! mouse buttons and a standing one while the microphone is muted.
//!
//! Buttons are read with Raw Input, which only listens (nothing is intercepted
//! or delayed) and says which device each event came from. Events from anything
//! but the G305 are dropped unread, and nothing is stored.
//!
//! Everything here runs on the tray thread. An exclusive fullscreen game covers
//! these windows; borderless fullscreen does not.
use super::{locked, wide};
use crate::tray::Status;
use std::{
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    UI::{
        HiDpi::GetDpiForSystem,
        Input::{KeyboardAndMouse::GetKeyNameTextW, *},
        WindowsAndMessaging::*,
    },
};

/// A G305 through its receiver, or plugged in directly.
const DEVICES: [&str; 2] = ["VID_046D&PID_C53F", "VID_046D&PID_4074"];
const SHOWN_FOR_MS: u32 = 1400;
const HIDE_TIMER: usize = 1;
const BACKGROUND: COLORREF = 0x001f1a1a;
const TEXT: COLORREF = 0x00f5f5f5;
const MUTED: COLORREF = 0x004a3ce0;

type Window = AtomicPtr<core::ffi::c_void>;
static FLASH: Window = AtomicPtr::new(ptr::null_mut());
static BADGE: Window = AtomicPtr::new(ptr::null_mut());
static FLASH_TEXT: Mutex<String> = Mutex::new(String::new());
static PENDING: Mutex<Option<String>> = Mutex::new(None);
static LISTENING: AtomicBool = AtomicBool::new(false);
/// Modifiers the mouse is holding, as bits of `MODIFIERS`.
static HELD: AtomicU8 = AtomicU8::new(0);
const MODIFIERS: [(u16, &str); 5] = [
    (0x11, "Ctrl"),
    (0x10, "Shift"),
    (0x12, "Alt"),
    (0x5B, "Win"),
    (0x5C, "Win"),
];

/// Text to show the next time the tray thread wakes up.
pub fn queue(text: &str) {
    *locked(&PENDING) = Some(text.to_owned());
}

fn scaled(value: i32) -> i32 {
    value * unsafe { GetDpiForSystem() } as i32 / 96
}

fn text_of(hwnd: HWND) -> (String, COLORREF) {
    if hwnd == BADGE.load(Ordering::Acquire) {
        ("●  Microphone muted".into(), MUTED)
    } else {
        (locked(&FLASH_TEXT).clone(), BACKGROUND)
    }
}

unsafe fn font() -> HFONT {
    unsafe {
        CreateFontW(
            -scaled(16),
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            wide("Segoe UI").as_ptr(),
        )
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut area = RECT::default();
                GetClientRect(hwnd, &mut area);
                let (text, background) = text_of(hwnd);
                let brush = CreateSolidBrush(background);
                FillRect(dc, &area, brush);
                DeleteObject(brush as _);
                let font = font();
                let previous = SelectObject(dc, font as _);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, TEXT);
                let text = wide(&text);
                DrawTextW(
                    dc,
                    text.as_ptr(),
                    -1,
                    &mut area,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(dc, previous);
                DeleteObject(font as _);
                EndPaint(hwnd, &paint);
                0
            }
            WM_TIMER => {
                KillTimer(hwnd, HIDE_TIMER);
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

pub unsafe fn create(instance: HINSTANCE) {
    let class = wide("RelayOverlay");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    unsafe {
        if RegisterClassW(&wc) == 0 {
            return;
        }
        for slot in [&FLASH, &BADGE] {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            SetLayeredWindowAttributes(hwnd, 0, 235, LWA_ALPHA);
            slot.store(hwnd, Ordering::Release);
        }
    }
}

/// Size the window to its text and put it on the primary screen without taking
/// focus: the badge in the top right corner, the rest bottom center.
unsafe fn show(hwnd: HWND) {
    unsafe {
        let (text, _) = text_of(hwnd);
        let text = wide(&text);
        let dc = GetDC(hwnd);
        let font = font();
        let previous = SelectObject(dc, font as _);
        let mut size = SIZE::default();
        GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32 - 1, &mut size);
        SelectObject(dc, previous);
        DeleteObject(font as _);
        ReleaseDC(hwnd, dc);

        let mut work = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, ptr::from_mut(&mut work).cast(), 0);
        let (width, height) = (size.cx + scaled(36), size.cy + scaled(18));
        let (x, y) = if hwnd == BADGE.load(Ordering::Acquire) {
            (work.right - width - scaled(16), work.top + scaled(16))
        } else {
            (
                (work.left + work.right - width) / 2,
                work.bottom - height - scaled(64),
            )
        };
        let corner = scaled(14);
        // The window owns the region from here on.
        SetWindowRgn(
            hwnd,
            CreateRoundRectRgn(0, 0, width + 1, height + 1, corner, corner),
            0,
        );
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(hwnd, ptr::null(), 1);
    }
}

unsafe fn flash(text: String) {
    let hwnd = FLASH.load(Ordering::Acquire);
    if hwnd.is_null() {
        return;
    }
    *locked(&FLASH_TEXT) = text;
    unsafe {
        show(hwnd);
        SetTimer(hwnd, HIDE_TIMER, SHOWN_FOR_MS, None);
    }
}

/// Start or stop listening, as the settings say.
unsafe fn listen(tray: HWND, on: bool) {
    if LISTENING.swap(on, Ordering::AcqRel) == on {
        return;
    }
    HELD.store(0, Ordering::Release);
    // Generic desktop page: mouse (2) and keyboard (6), the latter for buttons
    // assigned to shortcuts. INPUTSINK delivers them while Relay is not in front.
    let devices = [2u16, 6].map(|usage| RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: usage,
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { tray } else { ptr::null_mut() },
    });
    unsafe {
        RegisterRawInputDevices(
            devices.as_ptr(),
            devices.len() as u32,
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        );
    }
}

pub unsafe fn apply(tray: HWND, status: &Status) {
    unsafe {
        listen(tray, status.show_buttons);
        let badge = BADGE.load(Ordering::Acquire);
        if !badge.is_null() {
            let wanted = status.show_mute_badge;
            if wanted && IsWindowVisible(badge) == 0 {
                show(badge);
            } else if !wanted {
                ShowWindow(badge, SW_HIDE);
            }
        }
        if let Some(text) = locked(&PENDING).take() {
            flash(text);
        }
    }
}

unsafe fn from_mouse(device: *mut core::ffi::c_void) -> bool {
    let mut name = [0u16; 256];
    let mut length = name.len() as u32;
    let written = unsafe {
        GetRawInputDeviceInfoW(
            device,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if written == u32::MAX {
        return false;
    }
    let name = String::from_utf16_lossy(&name).to_ascii_uppercase();
    DEVICES.iter().any(|id| name.contains(id))
}

/// One `WM_INPUT`.
pub unsafe fn input(handle: LPARAM) {
    let mut raw: RAWINPUT = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let read = unsafe {
        GetRawInputData(
            handle as HRAWINPUT,
            RID_INPUT,
            ptr::from_mut(&mut raw).cast(),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX {
        return;
    }
    match raw.header.dwType {
        RIM_TYPEMOUSE => {
            let buttons = unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags } as u32;
            let name = if buttons & RI_MOUSE_BUTTON_4_DOWN != 0 {
                "Back"
            } else if buttons & RI_MOUSE_BUTTON_5_DOWN != 0 {
                "Forward"
            } else {
                // Movement, wheel and the main buttons are not shown.
                return;
            };
            if unsafe { from_mouse(raw.header.hDevice) } {
                unsafe { flash(name.into()) };
            }
        }
        RIM_TYPEKEYBOARD if unsafe { from_mouse(raw.header.hDevice) } => {
            let key = unsafe { raw.data.keyboard };
            unsafe { keyboard(&key) };
        }
        _ => {}
    }
}

/// A button assigned to a shortcut reaches Windows as ordinary key presses.
unsafe fn keyboard(key: &RAWKEYBOARD) {
    let up = key.Flags as u32 & RI_KEY_BREAK != 0;
    if let Some(bit) = MODIFIERS.iter().position(|(code, _)| *code == key.VKey) {
        let mask = 1 << bit;
        if up {
            HELD.fetch_and(!mask, Ordering::AcqRel);
        } else {
            HELD.fetch_or(mask, Ordering::AcqRel);
        }
        return;
    }
    if up {
        return;
    }
    let extended = if key.Flags as u32 & RI_KEY_E0 != 0 {
        1 << 24
    } else {
        0
    };
    let mut name = [0u16; 32];
    let length = unsafe {
        GetKeyNameTextW(
            ((key.MakeCode as i32) << 16) | extended,
            name.as_mut_ptr(),
            name.len() as i32,
        )
    };
    if length <= 0 {
        return;
    }
    let held = HELD.load(Ordering::Acquire);
    let mut parts: Vec<String> = MODIFIERS
        .iter()
        .enumerate()
        .filter(|(bit, _)| held & (1 << bit) != 0)
        .map(|(_, (_, name))| name.to_string())
        .collect();
    parts.push(String::from_utf16_lossy(&name[..length as usize]));
    unsafe { flash(parts.join(" + ")) };
}
