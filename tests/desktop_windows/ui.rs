use super::{
    app::{Outcome, Updater},
    controls::*,
    *,
};
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;

struct Profile(PathBuf);
impl Profile {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let id = SERIAL.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/desktop-ui-tests")
            .join(format!("{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir.join("updates.json"))
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(self.0.with_file_name("last-update-check.json"));
        let _ = fs::remove_file(self.0.with_file_name("update-cadence.lock"));
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir(dir);
            if let Some(common) = dir.parent() {
                let _ = fs::remove_dir(common);
            }
        }
    }
}

#[derive(Default)]
struct Calls {
    checks: usize,
    applied: Vec<String>,
    cancelled: usize,
    pending: bool,
}
struct FixtureUpdater(Rc<RefCell<Calls>>);

impl Updater for FixtureUpdater {
    fn check(&mut self) -> Result<(), String> {
        let mut calls = self.0.borrow_mut();
        assert!(!calls.pending);
        calls.pending = true;
        calls.checks += 1;
        Ok(())
    }
    fn poll(&mut self) -> Option<Result<Outcome, String>> {
        let mut calls = self.0.borrow_mut();
        if calls.pending {
            calls.pending = false;
            Some(Ok(Outcome::Offer {
                version: "1.2.3".into(),
                notes: "Microphone support\nUSB safe eject – café".into(),
            }))
        } else {
            None
        }
    }
    fn apply(&mut self, version: &str) -> Result<(), String> {
        self.0.borrow_mut().applied.push(version.into());
        Ok(())
    }
    fn cancel(&mut self) {
        let mut calls = self.0.borrow_mut();
        calls.pending = false;
        calls.cancelled += 1;
    }
}

struct Harness {
    // Window destruction happens before state backing its GWLP_USERDATA is dropped.
    window: Window,
    app: Box<RefCell<App>>,
    calls: Rc<RefCell<Calls>>,
    start: Moment,
}

impl Harness {
    fn new(profile: &Profile) -> Self {
        let window = Window::create().unwrap();
        let controls = Controls::new(window.0, instance()).unwrap();
        let calls = Rc::new(RefCell::new(Calls::default()));
        let start = Moment::now();
        let app = Box::new(RefCell::new(App::new(
            controls,
            profile.0.clone(),
            Box::new(FixtureUpdater(calls.clone())),
            start,
        )));
        unsafe {
            SetWindowLongPtrW(
                window.0,
                GWLP_USERDATA,
                (&*app as *const RefCell<App>) as isize,
            );
        }
        assert_eq!(unsafe { IsWindowVisible(window.0) }, 0);
        Self {
            window,
            app,
            calls,
            start,
        }
    }
    fn child(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.window.0, id) }
    }
    fn click(&self, id: i32) {
        unsafe {
            SendMessageW(self.child(id), BM_CLICK, 0, 0);
        }
    }
    fn timer(&self) {
        unsafe {
            SendMessageW(self.window.0, WM_TIMER, TIMER, 0);
        }
    }
    fn after(&self, secs: u64) {
        self.app.borrow_mut().tick(Moment {
            mono: self.start.mono + Duration::from_secs(secs),
            epoch: self.start.epoch.map(|v| v + secs),
        });
    }
    fn read(&self, hwnd: HWND) -> String {
        let mut buf = vec![0u16; unsafe { GetWindowTextLengthW(hwnd) } as usize + 1];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16(&buf[..n as usize]).unwrap()
    }
}

#[test]
fn actual_title_and_disabled_profile_survive_restart_without_launching_a_check() {
    let profile = Profile::new();
    let first = Harness::new(&profile);
    assert_eq!(
        first.read(first.window.0),
        concat!("RiverSwarm ", env!("CARGO_PKG_VERSION"))
    );
    first.click(AUTO);
    unsafe {
        SetWindowTextW(first.child(INTERVAL), wide("17").as_ptr());
    }
    first.click(SAVE);
    first.timer();
    first.after(60 * 60 * 24 * 60);
    assert_eq!(first.calls.borrow().checks, 0);
    drop(first);
    let second = Harness::new(&profile);
    assert_eq!(second.read(second.child(INTERVAL)), "17");
    assert_eq!(
        unsafe { SendMessageW(second.child(AUTO), BM_GETCHECK, 0, 0) },
        0
    );
    second.timer();
    second.after(60 * 60 * 24 * 60);
    assert_eq!(second.calls.borrow().checks, 0);
    second.click(CHECK);
    second.timer();
    assert_eq!(second.calls.borrow().checks, 1);
    assert!(second.read(second.child(STATUS)).contains("1.2.3"));
}

#[test]
fn native_offer_requires_consent_and_defer_observes_the_chosen_interval() {
    let profile = Profile::new();
    fs::write(&profile.0, br#"{"automatic":true,"minutes":2}"#).unwrap();
    let ui = Harness::new(&profile);
    assert_eq!(unsafe { IsWindowEnabled(ui.child(UPDATE)) }, 0);
    ui.timer();
    ui.timer();
    assert_eq!(ui.calls.borrow().checks, 1);
    assert!(ui.calls.borrow().applied.is_empty());
    assert_eq!(
        ui.read(ui.child(NOTES)),
        "Microphone support\r\nUSB safe eject – café"
    );
    assert_ne!(unsafe { IsWindowEnabled(ui.child(UPDATE)) }, 0);
    ui.click(DEFER);
    assert_eq!(unsafe { IsWindowEnabled(ui.child(UPDATE)) }, 0);
    assert!(ui.calls.borrow().applied.is_empty());
    ui.after(119);
    assert_eq!(ui.calls.borrow().checks, 1);
    ui.after(121);
    ui.after(122);
    assert_eq!(ui.calls.borrow().checks, 2);
    ui.click(UPDATE);
    assert_eq!(ui.calls.borrow().applied.as_slice(), ["1.2.3"]);
}

#[test]
fn corrupt_preferences_and_out_of_range_values_do_not_enable_network_checks() {
    let profile = Profile::new();
    fs::write(&profile.0, b"{bad json").unwrap();
    let ui = Harness::new(&profile);
    ui.timer();
    assert_eq!(ui.calls.borrow().checks, 0);
    ui.click(AUTO);
    unsafe {
        SetWindowTextW(ui.child(INTERVAL), wide("43201").as_ptr());
    }
    ui.click(SAVE);
    assert!(ui.read(ui.child(STATUS)).contains("43200"));
    assert_eq!(fs::read(&profile.0).unwrap(), b"{bad json");
    ui.click(CHECK);
    ui.click(AUTO);
    unsafe {
        SetWindowTextW(ui.child(INTERVAL), wide("").as_ptr());
    }
    ui.click(SAVE);
    assert_eq!(ui.calls.borrow().cancelled, 1);
    assert!(ui.read(ui.child(STATUS)).contains("off"));
}

#[test]
fn restarting_after_defer_preserves_interval_and_manual_check_remains_available() {
    let profile = Profile::new();
    fs::write(&profile.0, br#"{"automatic":true,"minutes":13}"#).unwrap();
    let first = Harness::new(&profile);
    first.timer();
    first.timer();
    first.click(DEFER);
    drop(first);
    let second = Harness::new(&profile);
    second.timer();
    second.after(60 * 12);
    assert_eq!(second.calls.borrow().checks, 0);
    second.click(CHECK);
    second.timer();
    assert_eq!(second.calls.borrow().checks, 1);
}

#[test]
fn wall_clock_rollback_limits_postponement_to_one_selected_interval() {
    let profile = Profile::new();
    fs::write(&profile.0, br#"{"automatic":true,"minutes":3}"#).unwrap();
    fs::write(
        profile.0.with_file_name("last-update-check.json"),
        b"18446744073709551615",
    )
    .unwrap();
    let ui = Harness::new(&profile);
    ui.timer();
    ui.after(179);
    assert_eq!(ui.calls.borrow().checks, 0);
    ui.after(181);
    assert_eq!(ui.calls.borrow().checks, 1);
}

#[test]
fn two_running_editions_share_one_automatic_check_and_respect_saved_deferral() {
    let profile = Profile::new();
    let one = Harness::new(&profile);
    let two = Harness::new(&profile);
    one.timer();
    two.timer();
    assert_eq!(one.calls.borrow().checks + two.calls.borrow().checks, 1);
    one.timer();
    one.click(DEFER);
    two.after(60 * 60);
    assert_eq!(two.calls.borrow().checks, 0);
    two.click(CHECK);
    assert_eq!(two.calls.borrow().checks, 1);
}
