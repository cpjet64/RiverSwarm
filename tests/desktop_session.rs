#![cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]

use std::{os::windows::process::CommandExt, path::Path, process::Command};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[test]
fn desktop_honors_shared_and_exclusive_sessions_and_interrupted_setup() {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/windows-delivery/session_startup.py");
    let output = Command::new("py")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-3", "-B"])
        .arg(script)
        .args(["--application", env!("CARGO_BIN_EXE_riverswarm-desktop")])
        .output()
        .expect("start the Windows private desktop observer");
    assert!(
        output.status.success(),
        "Startup proof failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
