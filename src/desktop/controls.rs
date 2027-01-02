use std::{io, ptr, sync::OnceLock};

use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND, RECT},
    Graphics::Gdi::{ANTIALIASED_QUALITY, CreateFontW, DEFAULT_CHARSET, DeleteObject, HFONT},
    UI::{
        HiDpi::GetDpiForSystem,
        Input::KeyboardAndMouse::{EnableWindow, SetFocus},
        WindowsAndMessaging::*,
    },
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
const WARNING: i32 = 110;
pub const WIDTH: i32 = 780;
pub const HEIGHT: i32 = 488;
const SS_ETCHEDHORZ: u32 = 16;
const SS_ETCHEDVERT: u32 = 17;

fn work_area() -> Option<RECT> {
    let mut area = RECT::default();
    let bounds = ptr::addr_of_mut!(area).cast();
    (unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, bounds, 0) } != 0).then_some(area)
}

pub(super) fn center(width: i32, height: i32) -> (i32, i32) {
    match work_area() {
        Some(area) => (
            area.left + (area.right - area.left - width).max(0) / 2,
            area.top + (area.bottom - area.top - height).max(0) / 2,
        ),
        None => (CW_USEDEFAULT, CW_USEDEFAULT),
    }
}

pub fn scale(n: i32) -> i32 {
    static DPI: OnceLock<i32> = OnceLock::new();
    let dpi = DPI.get_or_init(|| {
        let system = unsafe { GetDpiForSystem() }.max(96) as i32;
        let Some(area) = work_area() else {
            return system;
        };
        // Leave the non-client frame and caption on screen on small hosts.
        let horizontal = (area.right - area.left) * 96 / (WIDTH + 20);
        let vertical = (area.bottom - area.top) * 96 / (HEIGHT + 48);
        system.min(horizontal).min(vertical).max(96)
    });
    (n * dpi + 48) / 96
}

pub struct Controls {
    pub window: HWND,
    instance: HINSTANCE,
    normal: HFONT,
    heading: HFONT,
    emphasis: HFONT,
}

impl Drop for Controls {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.normal);
            DeleteObject(self.heading);
            DeleteObject(self.emphasis);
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
            ANTIALIASED_QUALITY.into(),
            0,
            wide("Segoe UI").as_ptr(),
        )
    }
}

impl Controls {
    pub fn new(window: HWND, instance: HINSTANCE) -> Result<Self, String> {
        let controls = Self {
            window,
            instance,
            normal: ui_font(15, 400),
            heading: ui_font(22, 600),
            emphasis: ui_font(15, 600),
        };
        if [controls.normal, controls.heading, controls.emphasis]
            .iter()
            .any(|f| f.is_null())
        {
            return Err(io::Error::last_os_error().to_string());
        }
        controls.layout()?;
        controls.offer(false);
        Ok(controls)
    }

    fn layout(&self) -> Result<(), String> {
        self.label(WARNING, "Development preview", [20, 14, 181, 24])?;
        self.font(WARNING, self.emphasis);
        self.label(
            0,
            "For disposable VMs only. Do not run live workloads or store valuable data.",
            [210, 14, 550, 24],
        )?;
        self.add(0, "STATIC", "", SS_ETCHEDHORZ, [20, 46, 740, 2])?;
        self.add(0, "STATIC", "", SS_ETCHEDVERT, [452, 65, 2, 403])?;
        self.vm_layout()?;
        self.heading(TITLE, "Software updates", [474, 62, 286, 34])?;
        self.add(
            AUTO,
            "BUTTON",
            "Check automatically",
            BS_AUTOCHECKBOX as u32 | WS_GROUP | WS_TABSTOP,
            [474, 103, 286, 28],
        )?;
        self.label(0, "Interval (minutes)", [474, 145, 168, 24])?;
        self.input(INTERVAL, ES_NUMBER as u32, [648, 142, 112, 27])?;
        self.button(SAVE, "Save settings", [474, 181, 138, 31])?;
        self.button(CHECK, "Check now", [622, 181, 138, 31])?;
        self.output(STATUS, [474, 225, 286, 65])?;
        self.label(0, "Release notes", [474, 303, 286, 23])?;
        self.output(NOTES, [474, 328, 286, 96])?;
        self.button(UPDATE, "Update", [474, 437, 138, 31])?;
        self.button(DEFER, "Defer", [622, 437, 138, 31])
    }

    pub(super) fn add(
        &self,
        id: i32,
        class: &str,
        label: &str,
        style: u32,
        [x, y, w, h]: [i32; 4],
    ) -> Result<(), String> {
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
                self.instance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, self.normal as usize, 0);
        }
        Ok(())
    }

    fn font(&self, id: i32, font: HFONT) {
        unsafe {
            SendMessageW(self.item(id), WM_SETFONT, font as usize, 0);
        }
    }

    pub(super) fn label(&self, id: i32, text: &str, area: [i32; 4]) -> Result<(), String> {
        self.add(id, "STATIC", text, 0, area)
    }

    pub(super) fn heading(&self, id: i32, text: &str, area: [i32; 4]) -> Result<(), String> {
        self.label(id, text, area)?;
        self.font(id, self.heading);
        Ok(())
    }

    pub(super) fn button(&self, id: i32, text: &str, area: [i32; 4]) -> Result<(), String> {
        self.add(id, "BUTTON", text, WS_TABSTOP, area)
    }

    pub(super) fn input(&self, id: i32, style: u32, area: [i32; 4]) -> Result<(), String> {
        let flags = WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32 | style;
        self.add(id, "EDIT", "", flags, area)
    }

    pub(super) fn output(&self, id: i32, area: [i32; 4]) -> Result<(), String> {
        let style = (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32;
        self.add(
            id,
            "EDIT",
            "",
            WS_TABSTOP | WS_BORDER | WS_VSCROLL | style,
            area,
        )
    }

    pub(super) fn focus(&self, id: i32) {
        unsafe {
            SetFocus(self.item(id));
        }
    }

    pub(super) fn item(&self, id: i32) -> HWND {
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
