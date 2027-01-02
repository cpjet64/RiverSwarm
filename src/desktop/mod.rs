use std::{cell::RefCell, ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path, ptr};

use windows_sys::Win32::{
    Foundation::{
        ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
    },
    Graphics::Gdi::{
        COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor, GetSysColorBrush, HDC, SetBkColor,
        SetTextColor,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
};

mod app;
mod cadence;
mod controls;
mod diagnostic;
#[path = "../update/handoff/stage.rs"]
mod handoff;
mod manager;
mod session;
mod settings;
mod vm_controls;
use riverswarm::update_trust as trust;
mod worker;

use app::App;
use cadence::Moment;
use controls::Controls;
use worker::Worker;

const CLASS: &str = "RiverSwarmDesktop";
const TITLE: &str = concat!("RiverSwarm ", env!("CARGO_PKG_VERSION"));
const TIMER: usize = 1;

pub fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0]).collect()
}
pub fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

pub fn show_error(error: &str) {
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            wide(error).as_ptr(),
            wide(TITLE).as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(ptr::null()) }
}

fn register() -> Result<(), String> {
    let name = wide(CLASS);
    let class = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance(),
        lpszClassName: name.as_ptr(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_WINDOW as usize + 1) as _,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0
        && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
    {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(())
}

struct Window(HWND);

impl Window {
    fn create() -> Result<Self, String> {
        register()?;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: controls::scale(controls::WIDTH),
            bottom: controls::scale(controls::HEIGHT),
        };
        if unsafe { AdjustWindowRectEx(&mut rect, style, 0, WS_EX_CONTROLPARENT) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let (x, y) = controls::center(rect.right - rect.left, rect.bottom - rect.top);
        let h = unsafe {
            CreateWindowExW(
                WS_EX_CONTROLPARENT,
                wide(CLASS).as_ptr(),
                wide(TITLE).as_ptr(),
                style,
                x,
                y,
                rect.right - rect.left,
                rect.bottom - rect.top,
                ptr::null_mut(),
                ptr::null_mut(),
                instance(),
                ptr::null(),
            )
        };
        if h.is_null() {
            Err(io::Error::last_os_error().to_string())
        } else {
            Ok(Self(h))
        }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CTLCOLORSTATIC {
        // Match static labels and read-only text to the user's system color scheme.
        unsafe {
            SetBkColor(w as HDC, GetSysColor(COLOR_WINDOW));
            SetTextColor(w as HDC, GetSysColor(COLOR_WINDOWTEXT));
            return GetSysColorBrush(COLOR_WINDOW) as isize;
        }
    }
    if msg == WM_DESTROY {
        unsafe {
            KillTimer(h, TIMER);
            PostQuitMessage(0);
        }
        return 0;
    }
    if msg == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
        }
    }
    if msg == WM_CLOSE || msg == WM_QUERYENDSESSION {
        let data = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *const RefCell<App>;
        if !data.is_null()
            && !unsafe { &*data }
                .try_borrow()
                .is_ok_and(|app| app.can_close())
        {
            return 0;
        }
    }
    if msg == WM_COMMAND || (msg == WM_TIMER && w == TIMER) {
        let data = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *const RefCell<App>;
        if !data.is_null() {
            // Child controls may notify this window synchronously while being updated.
            if let Ok(mut app) = unsafe { &*data }.try_borrow_mut() {
                let id = (w & 0xffff) as i32;
                let event = (w >> 16) as u32;
                if msg == WM_COMMAND
                    && (event == BN_CLICKED || (id == vm_controls::LIST && event == LBN_SELCHANGE))
                {
                    let action = if id == IDCANCEL {
                        vm_controls::CANCEL
                    } else {
                        id
                    };
                    app.command(action, Moment::now());
                } else if msg == WM_TIMER && app.tick(Moment::now()) {
                    unsafe {
                        PostMessageW(h, WM_CLOSE, 0, 0);
                    }
                }
                if let Err(error) = arm_timer(h, &app) {
                    app.controls.text(controls::STATUS, &error);
                }
            }
        }
        return 0;
    }
    unsafe { DefWindowProcW(h, msg, w, l) }
}

fn arm_timer(h: HWND, app: &App) -> Result<(), String> {
    match app.timer_delay(Moment::now()) {
        Some(delay) if unsafe { SetTimer(h, TIMER, delay, None) } == 0 => Err(format!(
            "Windows could not set the update timer: {}",
            io::Error::last_os_error()
        )),
        None => {
            unsafe {
                KillTimer(h, TIMER);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn messages(h: HWND) -> Result<(), String> {
    let mut m = MSG::default();
    loop {
        let got = unsafe { GetMessageW(&mut m, ptr::null_mut(), 0, 0) };
        if got == 0 {
            return Ok(());
        }
        if got < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        unsafe {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}

pub fn run() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let root = exe.parent().ok_or("Missing application directory.")?;
    let journal = root.join(".riverswarm-update-journal.json");
    let Some(_session) = session::Session::try_open(root)? else {
        return Ok(());
    };
    let mut worker = Worker::new(root);
    if journal.try_exists().map_err(|e| e.to_string())? {
        return worker.recover();
    }
    unsafe {
        SetProcessDPIAware();
    }
    let window = Window::create()?;
    let controls = Controls::new(window.0, instance())?;
    let app = Box::new(RefCell::new(App::new(
        controls,
        settings::path()?,
        Box::new(worker),
        Moment::now(),
    )));
    app.borrow_mut().open_library();
    // The box outlives message dispatch. Clear the pointer before dropping it.
    unsafe {
        SetWindowLongPtrW(
            window.0,
            GWLP_USERDATA,
            (&*app as *const RefCell<App>) as isize,
        );
    }
    if let Err(error) = arm_timer(window.0, &app.borrow()) {
        unsafe {
            SetWindowLongPtrW(window.0, GWLP_USERDATA, 0);
        }
        return Err(error);
    }
    unsafe {
        ShowWindow(window.0, SW_SHOWNORMAL);
        SetFocus(GetNextDlgTabItem(window.0, ptr::null_mut(), 0));
    }
    let result = messages(window.0);
    unsafe {
        if IsWindow(window.0) != 0 {
            SetWindowLongPtrW(window.0, GWLP_USERDATA, 0);
        }
    }
    drop(window);
    drop(app);
    result
}

#[cfg(test)]
#[path = "../../tests/desktop_windows/ui.rs"]
mod tests;
