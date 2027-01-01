mod apply;
mod arguments;
mod download;
#[path = "handoff/parent.rs"]
mod handoff;
mod release;
mod transport;

use arguments::{Action, Parent, Request};
use release::Release;
use riverswarm::update_trust::{verify_asset, verify_package};
use std::{
    ffi::OsString,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

pub(super) use download::file_sha256;
pub(super) use release::compare_versions;

fn query(current: &str) -> Result<Option<Release>, String> {
    let data = transport::latest()?;
    release::offer(data.as_deref(), current)
}

fn check(current: &str) -> Result<(), String> {
    use serde_json::json;
    let message = match query(current)? {
        Some(info) => json!({"available":true,"version":info.version,"notes":info.notes}),
        None => json!({"available":false}),
    };
    println!("{message}");
    Ok(())
}

fn reopen(root: &Path) -> Result<(), String> {
    let package = verify_package(root, None)?;
    let mut cmd = Command::new(root.join("riverswarm-desktop.exe"));
    cmd.current_dir(root)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("Could not reopen RiverSwarm: {e}"))?;
    drop(package);
    Ok(())
}

fn display_failure(message: &str) {
    let text: Vec<_> = message
        .chars()
        .filter(|c| *c != '\0')
        .take(1600)
        .collect::<String>()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let title: Vec<_> = "RiverSwarm update".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

fn after_exit(root: &Path, result: Result<(), String>) -> Result<(), String> {
    match result.and_then(|()| reopen(root)) {
        Ok(()) => Ok(()),
        Err(error) => {
            display_failure(&format!(
                "RiverSwarm could not complete the update.\n\n{error}"
            ));
            Err(error)
        }
    }
}

fn enter_verified_stage(entry: &Path) -> Result<(), String> {
    handoff::verify_copy(entry)?;
    let own_image = std::env::current_exe().map_err(|e| e.to_string())?;
    let stage = own_image
        .parent()
        .ok_or("Missing updater stage directory.")?;
    // Windows retains an open directory handle for a process's working directory.
    // Leave the live package before its MSI or portable files can be replaced.
    std::env::set_current_dir(stage).map_err(|e| e.to_string())
}

fn apply_update(root: &Path, current: &str, expected: &str, parent: &Parent) -> Result<(), String> {
    let desktop = handoff::authorize(root, parent.pid, &parent.event)?;
    let current_guard = verify_package(root, Some(current))?;
    enter_verified_stage(current_guard.entry())?;
    let installed = apply::inspect(root)?;
    if installed.version != current {
        return Err("The running copy has changed version.".into());
    }
    let release = query(current)?.ok_or("The approved release is unavailable.")?;
    if release.version != expected {
        return Err("The release changed. Check again before updating.".into());
    }
    let pair = match installed.kind {
        apply::Kind::Installed => release.installed,
        apply::Kind::Portable => release.portable,
    };
    drop(installed);
    let mut downloads = download::Downloads::create()?;
    let catalog = downloads.fetch(&pair.catalog)?;
    let asset = downloads.fetch(&pair.package)?;
    let verified = verify_asset(&asset, &catalog, &pair.package.name)?;
    let locked_digest = format!(
        "sha256:{}",
        verified
            .sha256()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    if pair.package.digest.as_deref() != Some(&locked_digest) {
        return Err("The verified package differs from the approved GitHub asset.".into());
    }
    drop(current_guard);
    desktop.signal_and_wait()?;
    let result = apply::install(root, &asset, current, expected);
    drop(verified);
    after_exit(root, result)
}

fn recover(root: &Path, parent: &Parent) -> Result<(), String> {
    let desktop = handoff::authorize(root, parent.pid, &parent.event)?;
    let staged = root.join(".riverswarm-transaction/new");
    let guard = verify_package(&staged, None)?;
    enter_verified_stage(guard.entry())?;
    drop(guard);
    desktop.signal_and_wait()?;
    after_exit(root, apply::recover(root))
}

pub fn run(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let request = Request::parse(args)?;
    let root: PathBuf = std::env::current_dir().map_err(|e| e.to_string())?;
    match request.action {
        Action::Check => check(&request.current),
        Action::Apply { expected, parent } => {
            apply_update(&root, &request.current, &expected, &parent)
        }
        Action::Recover(parent) => recover(&root, &parent),
    }
}

#[cfg(test)]
mod tests;
