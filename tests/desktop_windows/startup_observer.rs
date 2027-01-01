use std::{os::windows::process::CommandExt, path::Path, process::Command};

pub fn run(mode: &str, executable: &Path) {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/windows-delivery/session_startup.py");
    let output = Command::new("py")
        .creation_flags(0x08000000)
        .args(["-3", "-B"])
        .arg(script)
        .arg(mode)
        .arg(executable)
        .output()
        .expect("start the Windows private desktop observer");
    assert!(
        output.status.success(),
        "Startup proof failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
