//! Bind an update request to the desktop process that actually launched this image.
#[path = "cache.rs"]
mod cache;

use cache::{Cache, digest, regular, same_path};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            EVENT_MODIFY_STATE, GetCurrentProcess, GetProcessTimes, OpenEventW, OpenProcess,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
            SetEvent, WaitForSingleObject,
        },
    },
};

pub struct DesktopHandoff {
    desktop: OwnedHandle,
    ready: OwnedHandle,
}

fn opened(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

fn parent_id() -> io::Result<u32> {
    let snapshot = opened(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32ProcessID == std::process::id() {
            return Ok(entry.th32ParentProcessID);
        }
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Err(io::Error::other(
        "Cannot identify the updater's launching process.",
    ))
}

fn created(process: HANDLE) -> io::Result<u64> {
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let result =
        unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

fn image_name(process: HANDLE) -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
}

fn event_suffix(event: &str) -> bool {
    event
        .strip_prefix(r"Local\RiverSwarm.Update.")
        .is_some_and(|suffix| {
            suffix.len() == 32
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn bind(root: &Path, pid: u32, event: &str) -> io::Result<DesktopHandoff> {
    if !event_suffix(event) || pid == 0 || !root.is_absolute() {
        return Err(io::Error::other("Invalid RiverSwarm update handshake."));
    }
    let desktop = opened(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    })?;
    let process = desktop.as_raw_handle();
    let child_created = created(unsafe { GetCurrentProcess() })?;
    if parent_id()? != pid
        || created(process)? > child_created
        || unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT
        || !same_path(&image_name(process)?, &root.join("riverswarm-desktop.exe"))?
    {
        return Err(io::Error::other(
            "Only the launching RiverSwarm desktop can request this update.",
        ));
    }
    let name = OsStr::new(event)
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let ready = opened(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) })?;
    Ok(DesktopHandoff { desktop, ready })
}

/// Open the exact parent process and its private event before starting the download.
pub fn authorize(root: &Path, pid: u32, event: &str) -> Result<DesktopHandoff, String> {
    bind(root, pid, event).map_err(|e| e.to_string())
}

impl DesktopHandoff {
    /// Call once verified release bytes and all required stage files are ready.
    pub fn signal_and_wait(self) -> Result<(), String> {
        let desktop = self.desktop.as_raw_handle();
        if unsafe { WaitForSingleObject(desktop, 0) } != WAIT_TIMEOUT {
            return Err("The requesting RiverSwarm desktop has already exited.".into());
        }
        if unsafe { SetEvent(self.ready.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        match unsafe { WaitForSingleObject(desktop, 30_000) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err("The desktop did not exit before the update deadline.".into()),
            _ => Err(io::Error::last_os_error().to_string()),
        }
    }
}

fn compare_copy(entry: &Path, cache: &Cache, actual: &Path) -> io::Result<()> {
    let source = regular(entry)?;
    let expected = digest(&source)?;
    let cached = cache.named(&expected);
    if !same_path(actual, &cached)?
        || same_path(actual, entry)?
        || digest(&regular(&cached)?)? != expected
    {
        return Err(io::Error::other(
            "The running updater does not match the verified package.",
        ));
    }
    Ok(())
}

/// Requires an authenticated source path held open by the caller's package guard.
pub fn verify_copy(entry: &Path) -> Result<(), String> {
    let cache = Cache::open(false).map_err(|e| e.to_string())?;
    let actual = std::env::current_exe().map_err(|e| e.to_string())?;
    compare_copy(entry, &cache, &actual).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "parent_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "image_tests.rs"]
mod image_tests;
