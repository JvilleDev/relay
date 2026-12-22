//! One click-through pill at the bottom of the screen, drawn over everything
//! else, for mouse buttons, the microphone and devices
//! coming and going. It slides in, stays and leaves.
//!
//! Buttons are read with Raw Input, which only listens (nothing is intercepted
//! or delayed) and says which device each event came from. Events from anything
//! but the G305 are dropped unread, and nothing is stored.
//!
//! Everything here runs on the tray thread. An exclusive fullscreen game covers
//! the pill; borderless fullscreen does not.
use super::{locked, wide};
use crate::tray::{Glyph, Status, envelope};
use std::{
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering},
    },
    time::Instant,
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
/// Entrance, rest and exit of the pill, in milliseconds.
const ENTER_MS: u32 = 180;
const HOLD_MS: u32 = 1300;
const LEAVE_MS: u32 = 240;
const FRAME_TIMER: usize = 1;
const FRAME_MS: u32 = 15;
const OPACITY: f32 = 240.;
const BACKGROUND: COLORREF = 0x001f1a1a;
const TEXT: COLORREF = 0x00f5f5f5;
/// The crossed microphone is red (0x00BBGGRR).
const ALERT: COLORREF = 0x005c5cff;

static PILL: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(ptr::null_mut());
/// What the pill says, and since when.
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
static PENDING: Mutex<Option<(Glyph, String)>> = Mutex::new(None);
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

struct Shown {
    glyph: Glyph,
    text: String,
    since: Instant,
    /// Where it rests, and its size.
    place: RECT,
}

/// Shown the next time the tray thread wakes up.
pub fn queue(glyph: Glyph, text: &str) {
    *locked(&PENDING) = Some((glyph, text.to_owned()));
}

fn scaled(value: i32) -> i32 {
    value * unsafe { GetDpiForSystem() } as i32 / 96
}

/// Segoe MDL2 Assets, present on Windows 10 and 11.
fn symbol(glyph: Glyph) -> (&'static str, COLORREF) {
    match glyph {
        Glyph::Mouse => ("\u{E962}", TEXT),
        Glyph::Headset => ("\u{E7F6}", TEXT),
        Glyph::Mic => ("\u{E720}", TEXT),
        Glyph::MicOff => ("\u{EC54}", ALERT),
    }
}

unsafe fn font(face: &str, height: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -scaled(height),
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
            wide(face).as_ptr(),
        )
    }
}

unsafe fn icon_font() -> HFONT {
    unsafe { font("Segoe MDL2 Assets", 18) }
}

unsafe fn text_font() -> HFONT {
    unsafe { font("Segoe UI", 16) }
}

unsafe fn draw(dc: HDC, font: HFONT, color: COLORREF, text: &str, mut area: RECT, align: u32) {
    let text = wide(text);
    unsafe {
        let previous = SelectObject(dc, font as _);
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            text.as_ptr(),
            -1,
            &mut area,
            align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, previous);
        DeleteObject(font as _);
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut paint);
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let brush = CreateSolidBrush(BACKGROUND);
        FillRect(dc, &area, brush);
        DeleteObject(brush as _);
        SetBkMode(dc, TRANSPARENT as _);
        if let Some(shown) = locked(&SHOWN).as_ref() {
            let (symbol, color) = symbol(shown.glyph);
            let mut icon = area;
            icon.left = scaled(18);
            icon.right = icon.left + scaled(20);
            draw(dc, icon_font(), color, symbol, icon, DT_CENTER);
            let mut text = area;
            text.left = icon.right + scaled(10);
            draw(dc, text_font(), TEXT, &shown.text, text, DT_LEFT);
        }
        EndPaint(hwnd, &paint);
    }
}

/// Put the pill where this moment of the animation wants it.
unsafe fn frame(hwnd: HWND) {
    let Some((place, elapsed)) = locked(&SHOWN)
        .as_ref()
        .map(|s| (s.place, s.since.elapsed().as_millis() as u32))
    else {
        return;
    };
    unsafe {
        let Some((visible, sunk)) = envelope(elapsed, ENTER_MS, HOLD_MS, LEAVE_MS) else {
            KillTimer(hwnd, FRAME_TIMER);
            ShowWindow(hwnd, SW_HIDE);
            *locked(&SHOWN) = None;
            return;
        };
        SetLayeredWindowAttributes(hwnd, 0, (visible * OPACITY) as u8, LWA_ALPHA);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            place.left,
            place.top + (sunk * scaled(22) as f32) as i32,
            place.right - place.left,
            place.bottom - place.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_TIMER => {
                frame(hwnd);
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
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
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
        PILL.store(hwnd, Ordering::Release);
    }
}

/// Say something in the pill, without taking focus. One already on screen
/// changes in place instead of coming in again.
unsafe fn flash(glyph: Glyph, text: String) {
    let hwnd = PILL.load(Ordering::Acquire);
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let wide_text = wide(&text);
        let dc = GetDC(hwnd);
        let font = text_font();
        let previous = SelectObject(dc, font as _);
        let mut size = SIZE::default();
        GetTextExtentPoint32W(
            dc,
            wide_text.as_ptr(),
            wide_text.len() as i32 - 1,
            &mut size,
        );
        SelectObject(dc, previous);
        DeleteObject(font as _);
        ReleaseDC(hwnd, dc);

        let mut work = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, ptr::from_mut(&mut work).cast(), 0);
        let (width, height) = (size.cx + scaled(18 + 20 + 10 + 20), scaled(40));
        let left = (work.left + work.right - width) / 2;
        let top = work.bottom - height - scaled(64);
        let now = Instant::now();
        {
            let mut shown = locked(&SHOWN);
            // Resume the entrance from as visible as the pill is now.
            let visible = shown
                .as_ref()
                .and_then(|s| {
                    let elapsed = s.since.elapsed().as_millis() as u32;
                    envelope(elapsed, ENTER_MS, HOLD_MS, LEAVE_MS)
                })
                .map_or(0., |(visible, _)| visible);
            // Inverse of the entrance's ease-out.
            let progress = 1. - (1. - visible).cbrt();
            let since = now - std::time::Duration::from_millis((progress * ENTER_MS as f32) as u64);
            *shown = Some(Shown {
                glyph,
                text,
                since,
                place: RECT {
                    left,
                    top,
                    right: left + width,
                    bottom: top + height,
                },
            });
        }
        // The window owns the region from here on.
        SetWindowRgn(
            hwnd,
            CreateRoundRectRgn(0, 0, width + 1, height + 1, height, height),
            0,
        );
        frame(hwnd);
        InvalidateRect(hwnd, ptr::null(), 1);
        SetTimer(hwnd, FRAME_TIMER, FRAME_MS, None);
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
        if let Some((glyph, text)) = locked(&PENDING).take() {
            flash(glyph, text);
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
                unsafe { flash(Glyph::Mouse, name.into()) };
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
    unsafe { flash(Glyph::Mouse, parts.join(" + ")) };
}
