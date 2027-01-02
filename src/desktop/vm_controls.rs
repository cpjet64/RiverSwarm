use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use riverswarm::vm::{Acceleration, Config};
use windows_sys::Win32::{
    Foundation::SIZE,
    Graphics::Gdi::{GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject},
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
};

use super::{TITLE, controls::Controls, wide};

pub(super) const LIST: i32 = 201;
pub(super) const NEW: i32 = 202;
pub(super) const REFRESH: i32 = 203;
pub(super) const DETAILS: i32 = 204;
pub(super) const START: i32 = 205;
pub(super) const ISO: i32 = 206;
pub(super) const STOP: i32 = 207;
pub(super) const FORCE: i32 = 208;
pub(super) const REMOVE: i32 = 209;
pub(super) const MESSAGE: i32 = 210;
const HEADING: i32 = 211;
const EMPTY: i32 = 212;
const GUIDE: i32 = 213;
const NAME: i32 = 220;
const CPUS: i32 = 221;
const MEMORY: i32 = 222;
const DISK: i32 = 223;
const ACCEL: i32 = 224;
pub(super) const CREATE: i32 = 225;
pub(super) const CANCEL: i32 = 226;
const NAME_LABEL: i32 = 230;
const CPU_LABEL: i32 = 231;
const MEMORY_LABEL: i32 = 232;
const DISK_LABEL: i32 = 233;
const ACCEL_LABEL: i32 = 234;

const EDITOR: &[i32] = &[
    NAME,
    CPUS,
    MEMORY,
    DISK,
    ACCEL,
    CREATE,
    CANCEL,
    NAME_LABEL,
    CPU_LABEL,
    MEMORY_LABEL,
    DISK_LABEL,
    ACCEL_LABEL,
];
const LIBRARY: &[i32] = &[NEW, REFRESH, DETAILS, START, ISO, STOP, FORCE, REMOVE];

impl Controls {
    pub(super) fn vm_layout(&self) -> Result<(), String> {
        self.heading(HEADING, "Virtual machines", [20, 62, 214, 34])?;
        let list = WS_TABSTOP
            | WS_BORDER
            | WS_VSCROLL
            | WS_HSCROLL
            | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32;
        self.add(LIST, "LISTBOX", "", list, [20, 107, 410, 134])?;
        self.heading(EMPTY, "", [20, 126, 410, 34])?;
        self.label(GUIDE, "", [20, 166, 410, 68])?;
        self.button(NEW, "&New VM", [239, 63, 91, 31])?;
        self.button(REFRESH, "&Refresh", [340, 63, 90, 31])?;
        self.label(DETAILS, "", [20, 252, 410, 42])?;
        self.button(START, "Start from &disk", [20, 297, 200, 31])?;
        self.button(ISO, "Start from &ISO…", [230, 297, 200, 31])?;
        self.button(STOP, "Sh&ut down", [20, 338, 130, 31])?;
        self.button(FORCE, "&Force stop…", [160, 338, 130, 31])?;
        self.button(REMOVE, "Re&move…", [300, 338, 130, 31])?;
        self.editor_layout()?;
        self.label(0, "VM status", [20, 383, 410, 22])?;
        self.output(MESSAGE, [20, 408, 410, 60])?;
        self.editor(false);
        Ok(())
    }

    fn editor_layout(&self) -> Result<(), String> {
        let number = ES_NUMBER as u32;
        self.label(NAME_LABEL, "&Name", [20, 110, 142, 24])?;
        self.input(NAME, 0, [170, 107, 260, 28])?;
        self.label(CPU_LABEL, "&Virtual CPUs", [20, 153, 142, 24])?;
        self.input(CPUS, number, [170, 150, 260, 28])?;
        self.label(MEMORY_LABEL, "&Memory (MiB)", [20, 196, 142, 24])?;
        self.input(MEMORY, number, [170, 193, 260, 28])?;
        self.label(DISK_LABEL, "&Disk (MiB)", [20, 239, 142, 24])?;
        self.input(DISK, number, [170, 236, 260, 28])?;
        self.label(ACCEL_LABEL, "&Acceleration", [20, 282, 142, 24])?;
        let style = WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
        self.add(ACCEL, "COMBOBOX", "", style, [170, 279, 260, 106])?;
        for label in ["Windows Hypervisor Platform", "Software emulation"] {
            let option = unsafe {
                SendMessageW(
                    self.item(ACCEL),
                    CB_ADDSTRING,
                    0,
                    wide(label).as_ptr() as isize,
                )
            };
            if option < 0 {
                return Err("Windows could not display the acceleration choices.".into());
            }
        }
        self.button(CREATE, "&Create VM", [170, 338, 125, 31])?;
        self.button(CANCEL, "Cance&l", [305, 338, 125, 31])
    }

    fn show(&self, id: i32, visible: bool) {
        unsafe {
            ShowWindow(self.item(id), if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub(super) fn editor(&self, editing: bool) {
        self.text(
            HEADING,
            if editing {
                "Create a VM"
            } else {
                "Virtual machines"
            },
        );
        for &id in LIBRARY {
            self.show(id, !editing);
        }
        for &id in EDITOR {
            self.show(id, editing);
        }
        for (id, value) in [(NAME, ""), (CPUS, "2"), (MEMORY, "2048"), (DISK, "16384")] {
            self.text(id, if editing { value } else { "" });
        }
        if editing {
            self.show(LIST, false);
            self.show(EMPTY, false);
            self.show(GUIDE, false);
            unsafe {
                SendMessageW(self.item(ACCEL), CB_SETCURSEL, 0, 0);
            }
            self.text(
                MESSAGE,
                "Create an empty virtual disk. Then choose Start from ISO to install a guest OS.",
            );
            self.focus(NAME);
        }
    }

    pub(super) fn library(&self, available: bool, empty: bool) {
        self.show(LIST, !empty);
        self.show(EMPTY, empty);
        self.show(GUIDE, empty);
        self.enable(NEW, available);
        if !available {
            self.text(EMPTY, "VM library unavailable");
            self.text(
                GUIDE,
                "Check the error below, then choose Refresh to try again.",
            );
        } else if empty {
            self.text(EMPTY, "No virtual machines yet");
            self.text(GUIDE, "Choose New VM, then Start from ISO to install a guest operating system on the new disk.");
        }
    }

    pub(super) fn selected(&self) -> Option<usize> {
        let index = unsafe { SendMessageW(self.item(LIST), LB_GETCURSEL, 0, 0) };
        usize::try_from(index).ok()
    }

    pub(super) fn rows(&self, rows: &[String], selected: usize) -> Result<(), String> {
        let list = self.item(LIST);
        unsafe {
            SendMessageW(list, LB_RESETCONTENT, 0, 0);
        }
        for row in rows {
            let index = unsafe { SendMessageW(list, LB_ADDSTRING, 0, wide(row).as_ptr() as isize) };
            if index < 0 {
                return Err("Windows could not display the VM list.".into());
            }
        }
        if !rows.is_empty() && unsafe { SendMessageW(list, LB_SETCURSEL, selected, 0) } < 0 {
            return Err("Windows could not select a VM.".into());
        }
        self.list_width(rows);
        Ok(())
    }

    // LISTBOX does not calculate its own horizontal scroll range.
    fn list_width(&self, rows: &[String]) {
        let list = self.item(LIST);
        unsafe {
            let dc = GetDC(list);
            if dc.is_null() {
                return;
            }
            let previous = SelectObject(dc, SendMessageW(list, WM_GETFONT, 0, 0) as _);
            let mut width = 0;
            for row in rows {
                let text = wide(row);
                let mut size = SIZE::default();
                if GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32 - 1, &mut size) != 0 {
                    width = width.max(size.cx + 8);
                }
            }
            SelectObject(dc, previous);
            ReleaseDC(list, dc);
            SendMessageW(list, LB_SETHORIZONTALEXTENT, width as usize, 0);
        }
    }

    fn value(&self, id: i32) -> Result<String, String> {
        let mut buffer = [0_u16; 256];
        let field = self.item(id);
        let len = unsafe { GetWindowTextW(field, buffer.as_mut_ptr(), buffer.len() as i32) };
        if unsafe { GetWindowTextLengthW(field) } != len {
            self.focus(id);
            return Err("This value is too long.".into());
        }
        String::from_utf16(&buffer[..len as usize]).map_err(|_| "Invalid text in the form.".into())
    }

    fn number<T: std::str::FromStr>(&self, id: i32, label: &str) -> Result<T, String> {
        self.value(id)?.parse().map_err(|_| {
            self.focus(id);
            format!("Enter a whole number for {label}.")
        })
    }

    pub(super) fn config(&self) -> Result<Config, String> {
        let name = self.value(NAME)?.trim().to_owned();
        if name.is_empty() {
            self.focus(NAME);
            return Err("Enter a name for this VM.".into());
        }
        let accel = match unsafe { SendMessageW(self.item(ACCEL), CB_GETCURSEL, 0, 0) } {
            0 => Acceleration::Native,
            1 => Acceleration::Software,
            _ => return Err("Select an acceleration mode.".into()),
        };
        Ok(Config {
            name,
            cpus: self.number(CPUS, "virtual CPUs")?,
            memory_mib: self.number(MEMORY, "memory in MiB")?,
            disk_mib: self.number(DISK, "disk size in MiB")?,
            accel,
        })
    }

    pub(super) fn confirm(&self, question: &str) -> bool {
        let style = MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2;
        unsafe {
            MessageBoxW(
                self.window,
                wide(question).as_ptr(),
                wide(TITLE).as_ptr(),
                style,
            ) == IDYES
        }
    }

    pub(super) fn choose_iso(&self) -> Result<Option<PathBuf>, String> {
        let mut path = vec![0_u16; 32768];
        let title = wide("Choose a bootable ISO");
        let filter = wide("ISO images (*.iso)\0*.iso\0");
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.window,
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_HIDEREADONLY
                | OFN_NOCHANGEDIR
                | OFN_DONTADDTORECENT,
            ..Default::default()
        };
        if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
            return match unsafe { CommDlgExtendedError() } {
                0 => Ok(None),
                code => Err(format!(
                    "Windows could not open the ISO picker (error {code})."
                )),
            };
        }
        let end = path
            .iter()
            .position(|&u| u == 0)
            .ok_or("The ISO path is too long.")?;
        Ok(Some(PathBuf::from(OsString::from_wide(&path[..end]))))
    }
}
