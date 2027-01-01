use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr,
};

use super::wide;
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
        ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, ERROR_SUCCESS, GetLastError, HANDLE,
    },
    Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE},
    System::{
        Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW},
        Threading::CreateMutexW,
    },
};

pub struct Session {
    _lock: File,
    instance: HANDLE,
}

impl Session {
    // None means an existing session or maintenance owns this installation.
    pub fn try_open(root: &Path) -> Result<Option<Self>, String> {
        let maintenance =
            || maintenance_path().map(|path| path.is_some_and(|p| same_folder(root, &p)));
        if maintenance()? {
            return Ok(None);
        }
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(root.join(".riverswarm-session.lock"))
        {
            Ok(file) => file,
            Err(e)
                if matches!(
                    e.raw_os_error().map(|code| code as u32),
                    Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(format!("Cannot open this RiverSwarm installation. {e}")),
        };
        // MSI can publish its maintenance marker while this process opens the lock.
        if maintenance()? {
            return Ok(None);
        }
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

fn same_folder(root: &Path, other: &Path) -> bool {
    match (root.canonicalize(), other.canonicalize()) {
        (Ok(a), Ok(b)) => a
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => root
            .to_string_lossy()
            .eq_ignore_ascii_case(&other.to_string_lossy()),
    }
}

fn maintenance_path() -> Result<Option<PathBuf>, String> {
    let key = wide("Software\\RiverSwarm\\Installer\\Maintenance");
    let value = wide("Directory");
    let mut buf = vec![0u16; 32768];
    let mut size = (buf.len() * 2) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            buf.truncate((size as usize / 2).min(buf.len()));
            if buf.last() == Some(&0) {
                buf.pop();
            }
            Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(&buf))))
        }
        _ => Err(format!(
            "Cannot check whether the installer is active (Windows error {code})."
        )),
    }
}
