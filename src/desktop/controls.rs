use std::{io, ptr};

use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND},
    Graphics::Gdi::{CreateFontW, DEFAULT_CHARSET, DeleteObject, HFONT},
    UI::{HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

use super::{settings::Policy, wide};

pub const AUTO: i32 = 101;
pub const INTERVAL: i32 = 102;
pub const SAVE: i32 = 103;
pub const CHECK: i32 = 104;
pub const STATUS: i32 = 105;
pub const NOTES: i32 = 106;
pub const UPDATE: i32 = 107;
pub const DEFER: i32 = 108;
const TITLE: i32 = 109;
pub const WIDTH: i32 = 548;
pub const HEIGHT: i32 = 423;

pub fn scale(n: i32) -> i32 {
    let dpi = unsafe { GetDpiForSystem() };
    (n * dpi.max(96) as i32 + 48) / 96
}

pub struct Controls {
    pub window: HWND,
    normal: HFONT,
    heading: HFONT,
}

impl Drop for Controls {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.normal);
            DeleteObject(self.heading);
        }
    }
}

fn ui_font(height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(height),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            0,
            0,
            wide("Segoe UI").as_ptr(),
        )
    }
}

impl Controls {
    pub fn new(window: HWND, instance: HINSTANCE) -> Result<Self, String> {
        let controls = Self {
            window,
            normal: ui_font(15, 400),
            heading: ui_font(23, 600),
        };
        if controls.normal.is_null() || controls.heading.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        controls.create_children(instance)?;
        controls.offer(false);
        Ok(controls)
    }

    fn create_children(&self, instance: HINSTANCE) -> Result<(), String> {
        let tb = WS_TABSTOP;
        let edit = (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL | tb;
        let fields = [
            (TITLE, "STATIC", "Software updates", 0, 22, 16, 500, 34),
            (
                AUTO,
                "BUTTON",
                "Check automatically",
                BS_AUTOCHECKBOX as u32 | tb,
                22,
                60,
                205,
                28,
            ),
            (0, "STATIC", "Interval (minutes)", 0, 22, 96, 148, 24),
            (
                INTERVAL,
                "EDIT",
                "",
                ES_NUMBER as u32 | WS_BORDER | tb,
                179,
                93,
                97,
                27,
            ),
            (SAVE, "BUTTON", "Save settings", tb, 294, 91, 111, 31),
            (CHECK, "BUTTON", "Check now", tb, 416, 91, 110, 31),
            (STATUS, "STATIC", "", 0, 22, 144, 504, 47),
            (0, "STATIC", "Release notes", 0, 22, 198, 504, 22),
            (NOTES, "EDIT", "", edit | WS_BORDER, 22, 223, 504, 129),
            (UPDATE, "BUTTON", "Update", tb, 308, 372, 102, 32),
            (DEFER, "BUTTON", "Defer", tb, 422, 372, 104, 32),
        ];
        for (id, class, label, style, x, y, w, h) in fields {
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    wide(label).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    scale(x),
                    scale(y),
                    scale(w),
                    scale(h),
                    self.window,
                    id as isize as HMENU,
                    instance,
                    ptr::null(),
                )
            };
            if hwnd.is_null() {
                return Err(io::Error::last_os_error().to_string());
            }
            let chosen = if id == TITLE {
                self.heading
            } else {
                self.normal
            };
            unsafe {
                SendMessageW(hwnd, WM_SETFONT, chosen as usize, 0);
            }
        }
        Ok(())
    }

    fn item(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.window, id) }
    }

    pub fn enable(&self, id: i32, value: bool) {
        unsafe {
            EnableWindow(self.item(id), value.into());
        }
    }

    pub fn text(&self, id: i32, value: &str) {
        unsafe {
            SetWindowTextW(self.item(id), wide(value).as_ptr());
        }
    }

    pub fn offer(&self, available: bool) {
        self.enable(UPDATE, available);
        self.enable(DEFER, available);
    }

    pub fn put_policy(&self, policy: Policy) {
        unsafe {
            SendMessageW(
                self.item(AUTO),
                BM_SETCHECK,
                usize::from(policy.automatic),
                0,
            );
        }
        self.text(INTERVAL, &policy.minutes.to_string());
    }

    pub fn policy(&self, previous_minutes: u32) -> Result<Policy, String> {
        let automatic = unsafe { SendMessageW(self.item(AUTO), BM_GETCHECK, 0, 0) == 1 };
        let mut text = [0_u16; 16];
        let n =
            unsafe { GetWindowTextW(self.item(INTERVAL), text.as_mut_ptr(), text.len() as i32) };
        let complete = unsafe { GetWindowTextLengthW(self.item(INTERVAL)) } == n;
        let minutes = String::from_utf16_lossy(&text[..n as usize])
            .parse::<u32>()
            .ok()
            .filter(|m| complete && (1..=super::settings::MAX_MINUTES).contains(m))
            .or_else(|| (!automatic).then_some(previous_minutes))
            .ok_or("Enter a check interval between 1 and 43200 minutes.")?;
        Ok(Policy { automatic, minutes })
    }
}
