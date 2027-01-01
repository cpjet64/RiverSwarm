//! Windows can rename a running image, but cannot unlink it until its last
//! process exits. Only removal through the cached Settings entry needs a relay.
use super::{Failure, Result, files, platform};
use std::{
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub(super) fn remove(cache: &Path, expected: &str) -> Result<()> {
    if files::hash(cache)?.as_deref() != Some(expected) {
        return Err("The setup cache was changed during removal.".into());
    }
    if cache.canonicalize()? != std::env::current_exe()?.canonicalize()? {
        return files::remove_file(cache);
    }
    let parent = cache.parent().ok_or("Missing setup cache folder.")?;
    let retired = parent.join(format!(".riverswarm-retired-{}.exe", files::tag()?));
    files::rename(cache, &retired, false)?;
    if let Err(error) = relay(&retired, expected) {
        files::rename(&retired, cache, false)?;
        return Err(error);
    }
    Ok(())
}

fn relay(retired: &Path, digest: &str) -> Result<()> {
    // The constant script is embedded in the signed setup, with no command
    // interpolation or disk script. Only an exact, hash-checked file is retired.
    let host = platform::system_directory()?.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(host)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
        ])
        .arg(include_str!("retire.ps1"))
        .env("RIVERSWARM_RETIRING", retired)
        .env("RIVERSWARM_DIGEST", digest)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut line = String::new();
    let pipe = child.stdout.take().expect("redirected setup relay output");
    if BufReader::new(pipe).read_line(&mut line).is_ok() && line.trim() == "ready" {
        // This process must exit before Windows can release its image.
        return Ok(());
    }
    let _ = child.kill();
    child.wait()?;
    Err(Failure::new(
        1603,
        "Windows could not schedule removal of the cached setup. Run Uninstall from the downloaded installer.",
    ))
}
