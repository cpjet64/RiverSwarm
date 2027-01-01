use std::{
    fs::{self, File},
    io,
    os::windows::{fs::MetadataExt, io::FromRawHandle},
    path::Path,
    ptr,
};

use super::{wide, wide_path};
use riverswarm::install::Scope;
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
        GENERIC_READ, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        OPEN_ALWAYS, OPEN_EXISTING,
    },
    System::Threading::CreateMutexW,
};

pub struct Session {
    _lock: File,
    instance: HANDLE,
}

fn open_lock(root: &Path, installed: bool) -> Result<Option<File>, String> {
    let path = wide_path(&root.join(".riverswarm-session.lock"));
    // Setup provisions a lock readable by every desktop user. Only the portable edition
    // creates one at first launch. Multiple readers may coexist, maintenance is exclusive.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ,
            ptr::null(),
            if installed {
                OPEN_EXISTING
            } else {
                OPEN_ALWAYS
            },
            FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let e = io::Error::last_os_error();
        return match e.raw_os_error().map(|code| code as u32) {
            Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => Ok(None),
            _ if installed && e.kind() == io::ErrorKind::NotFound => Err(
                "The RiverSwarm installation lock is missing. Run RiverSwarm Setup to repair this installation.".into(),
            ),
            _ => Err(format!("Cannot open this RiverSwarm installation. {e}")),
        };
    }
    let lock = unsafe { File::from_raw_handle(handle) };
    let metadata = lock
        .metadata()
        .map_err(|e| format!("Cannot open this RiverSwarm installation. {e}"))?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(
            "Cannot open this RiverSwarm installation. The session lock must be a regular file."
                .into(),
        );
    }
    Ok(Some(lock))
}

fn check_setup(root: &Path) -> Result<(), String> {
    match fs::symlink_metadata(root.join(".riverswarm-setup").join("intent.json")) {
        Ok(_) => Err(
            "RiverSwarm setup was interrupted. Close this message and run RiverSwarm Setup again to recover this installation.".into(),
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot check the RiverSwarm setup recovery state. {e}")),
    }
}

impl Session {
    // None means an existing session or maintenance owns this installation.
    pub fn try_open(root: &Path) -> Result<Option<Self>, String> {
        let Some(lock) = open_lock(root, Scope::at(root)?.is_some())? else {
            return Ok(None);
        };
        // Holding the read handle guarantees that setup cannot begin while we check its intent.
        check_setup(root)?;
        let text = root.as_os_str().to_string_lossy().to_lowercase();
        let id = text.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        let name = wide(&format!("Local\\RiverSwarm.Desktop.{id:016x}"));
        let instance = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if instance.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let existed = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        let session = Self {
            _lock: lock,
            instance,
        };
        Ok((!existed).then_some(session))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.instance);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/desktop_windows/session_lock.rs"]
mod tests;
