//! No QEMU or library access. Feed published runtime states to real hidden Win32 controls.
use super::super::{Window, instance};
use super::*;
use std::sync::mpsc::Receiver;
use windows_sys::Win32::{
    Foundation::{RECT, SIZE},
    Graphics::Gdi::{GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

fn machine(state: State) -> Vm {
    Vm {
        id: "0".repeat(32),
        name: "W".repeat(64),
        cpus: 1,
        memory_mib: 768,
        disk_mib: 64,
        accel: Acceleration::Software,
        state,
        last_error: (state == State::Failed).then_some("No boot media available.".into()),
    }
}

fn enabled(ui: &Controls, id: i32) -> bool {
    unsafe { IsWindowEnabled(ui.item(id)) != 0 }
}

fn assert_heading_fits(ui: &Controls, id: i32) {
    let handle = ui.item(id);
    let mut rect = RECT::default();
    let mut size = SIZE::default();
    let mut text = [0u16; 256];
    unsafe {
        assert_ne!(GetClientRect(handle, &mut rect), 0);
        let length = GetWindowTextW(handle, text.as_mut_ptr(), text.len() as i32);
        assert!(length > 0);
        let dc = GetDC(handle);
        assert!(!dc.is_null());
        let previous = SelectObject(dc, SendMessageW(handle, WM_GETFONT, 0, 0) as _);
        let measured = GetTextExtentPoint32W(dc, text.as_ptr(), length, &mut size);
        SelectObject(dc, previous);
        ReleaseDC(handle, dc);
        assert_ne!(measured, 0);
    }
    assert!(
        size.cx <= rect.right && size.cy <= rect.bottom,
        "Clipped heading {id}"
    );
}

#[test]
fn preview_and_panel_headings_fit_their_native_controls() {
    let window = Window::create().unwrap();
    let ui = Controls::new(window.0, instance()).unwrap();
    for id in [109, 110, 211] {
        assert_heading_fits(&ui, id);
    }
    ui.editor(true);
    assert_heading_fits(&ui, 211);
    drop(window);
}

#[test]
fn refused_shutdown_keeps_explicit_controls_and_explains_the_failure() {
    let window = Window::create().unwrap();
    let ui = Controls::new(window.0, instance()).unwrap();
    let mut manager = Manager::default();
    let mut guest = machine(State::Running);
    let reason = "Shutdown request failed. No ACPI support.";
    guest.last_error = Some(reason.into());
    manager.populate(&ui, vec![guest], None).unwrap();
    let mut text = [0_u16; 128];
    let len = unsafe { GetWindowTextW(ui.item(MESSAGE), text.as_mut_ptr(), text.len() as i32) };
    assert_eq!(String::from_utf16_lossy(&text[..len as usize]), reason);
    assert!(enabled(&ui, STOP) && enabled(&ui, FORCE));
    assert!(!enabled(&ui, REMOVE));
    drop(window);
}

#[test]
fn native_actions_follow_the_runtime_state_and_report_failures() {
    let window = Window::create().unwrap();
    let ui = Controls::new(window.0, instance()).unwrap();
    let mut manager = Manager::default();
    for (state, idle, graceful, force) in [
        (State::Stopped, true, false, false),
        (State::Starting, false, false, true),
        (State::Running, false, true, true),
        (State::Stopping, false, false, true),
        (State::Failed, true, false, false),
    ] {
        manager.populate(&ui, vec![machine(state)], None).unwrap();
        for id in [START, ISO, REMOVE] {
            assert_eq!(enabled(&ui, id), idle);
        }
        assert_eq!(enabled(&ui, STOP), graceful);
        assert_eq!(enabled(&ui, FORCE), force);
        assert_eq!(manager.polling(), !idle);
    }
    let mut text = [0_u16; 128];
    let len = unsafe { GetWindowTextW(ui.item(MESSAGE), text.as_mut_ptr(), text.len() as i32) };
    assert_eq!(
        String::from_utf16_lossy(&text[..len as usize]),
        "No boot media available."
    );
    let extent = unsafe { SendMessageW(ui.item(LIST), LB_GETHORIZONTALEXTENT, 0, 0) };
    let mut area = RECT::default();
    assert_ne!(unsafe { GetClientRect(ui.item(LIST), &mut area) }, 0);
    assert!(
        extent > area.right as isize,
        "Long names must scroll horizontally"
    );
    drop(window);
}

impl Manager {
    // Model the gap between a start click and the worker publishing its first state.
    pub(in crate::desktop) fn waiting_fixture(signal: Receiver<()>) -> Self {
        let job = Job {
            id: machine(State::Stopped).id,
            name: "Waiting".into(),
            starting: true,
            worker: thread::spawn(move || {
                signal
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .map_err(|e| e.to_string())
            }),
        };
        Self {
            jobs: vec![job],
            // As with a user editing a new VM, leave the actual library closed during polling.
            editing: true,
            ..Self::default()
        }
    }
}

#[test]
fn a_pending_start_disables_repeated_launch_and_removal_before_state_changes() {
    let window = Window::create().unwrap();
    let ui = Controls::new(window.0, instance()).unwrap();
    let (finish, signal) = std::sync::mpsc::channel();
    let mut manager = Manager::waiting_fixture(signal);
    manager.editing = false;
    manager
        .populate(&ui, vec![machine(State::Stopped)], None)
        .unwrap();
    assert!(manager.pending());
    assert!(manager.polling());
    for id in [START, ISO, REMOVE, STOP, FORCE] {
        assert!(!enabled(&ui, id));
    }
    finish.send(()).unwrap();
    manager.jobs.pop().unwrap().worker.join().unwrap().unwrap();
    drop(window);
}
