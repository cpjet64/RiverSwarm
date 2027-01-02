//! Simulate a pending launch without opening a guest or contacting an update service.
use super::super::{Window, instance};
use super::*;
use std::{cell::RefCell, path::Path, time::Duration};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*};

struct Offline(Option<Outcome>);

impl Updater for Offline {
    fn check(&mut self) -> Result<(), String> {
        panic!("Unexpected update check")
    }

    fn apply(&mut self, _: &str) -> Result<(), String> {
        panic!("An update attempted to interrupt a pending VM job")
    }

    fn cancel(&mut self) {}

    fn poll(&mut self) -> Option<Result<Outcome, String>> {
        self.0.take().map(Ok)
    }
}

#[test]
fn pending_guest_blocks_close_and_update_but_allows_defer_until_joined() {
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&scratch).unwrap();
    let profile = tempfile::tempdir_in(scratch).unwrap();
    let settings = profile.path().join("updates.json");
    std::fs::write(&settings, br#"{"automatic":false,"minutes":1}"#).unwrap();
    let window = Window::create().unwrap();
    let ui = Controls::new(window.0, instance()).unwrap();
    let mut app = App::new(ui, settings, Box::new(Offline(None)), Moment::now());
    let (finish, signal) = std::sync::mpsc::channel();
    app.manager = Manager::waiting_fixture(signal);
    app.offer = Some("9.9.9".into());
    app.update_buttons();
    assert_eq!(
        unsafe { IsWindowEnabled(app.controls.item(controls::UPDATE)) },
        0
    );
    assert_ne!(
        unsafe { IsWindowEnabled(app.controls.item(controls::DEFER)) },
        0
    );
    app.command(controls::UPDATE, Moment::now());
    assert!(app.timer_delay(Moment::now()).is_some());

    // Destroy the HWND before its app pointer, including on an assertion failure.
    let owned = (window, Box::new(RefCell::new(app)));
    let (window, app) = &owned;
    unsafe {
        SetWindowLongPtrW(
            window.0,
            GWLP_USERDATA,
            (&**app as *const RefCell<App>) as isize,
        );
        SendMessageW(window.0, WM_CLOSE, 0, 0);
        assert_ne!(IsWindow(window.0), 0);
    }
    finish.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.borrow().manager.pending() {
        assert!(Instant::now() < deadline);
        assert!(!app.borrow_mut().tick(Moment::now()));
        std::thread::yield_now();
    }
    assert_eq!(app.borrow().timer_delay(Moment::now()), None);
    unsafe {
        assert_ne!(
            IsWindowEnabled(app.borrow().controls.item(controls::UPDATE)),
            0
        );
        SendMessageW(window.0, WM_CLOSE, 0, 0);
        assert_eq!(IsWindow(window.0), 0);
    }
}

#[test]
fn an_accepted_update_blocks_queued_commands_until_window_destruction() {
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&scratch).unwrap();
    let profile = tempfile::tempdir_in(scratch).unwrap();
    let window = Window::create().unwrap();
    let ui = Controls::new(window.0, instance()).unwrap();
    let worker = Box::new(Offline(Some(Outcome::HandedOff)));
    let mut app = App::new(
        ui,
        profile.path().join("updates.json"),
        worker,
        Moment::now(),
    );
    app.handing_off = true;
    assert!(app.tick(Moment::now()));
    assert!(app.handing_off);
    app.command(controls::CHECK, Moment::now());
    drop(window);
}
