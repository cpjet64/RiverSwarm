//! All mutation is restricted to plain, single-link files in pinned folders.
use super::{Failure, Result};
use riverswarm::update_trust::{DirectoryGuard, pin_directory};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::*,
};

pub(super) fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn ensure_directory(path: &Path) -> Result<DirectoryGuard> {
    if !exists(path)? {
        let parent = path.parent().ok_or("Missing parent directory.")?;
        let _guard = ensure_directory(parent)?;
        if let Err(e) = fs::create_dir(path)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        return Ok(pin_directory(path)?);
    }
    Ok(pin_directory(path)?)
}

fn check(file: &File, limit: u64) -> Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
        || size > limit
    {
        return Err("Setup requires an ordinary local file with no links.".into());
    }
    Ok(())
}

pub(super) fn exclusive(path: &Path, create: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(create)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(0)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(32 | 33 | 80 | 183) => Failure::child(1618),
            _ => Failure::from(error),
        })?;
    check(&file, 0)?;
    Ok(file)
}

pub(super) fn open(path: &Path, limit: u64) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    check(&file, limit)?;
    Ok(file)
}

pub(super) fn hash(path: &Path) -> Result<Option<String>> {
    if !exists(path)? {
        return Ok(None);
    }
    let mut file = open(path, 1024 * 1024 * 1024)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(Some(format!("{:x}", hasher.finalize())))
}

pub(super) fn put(source: &Path, dest: &Path) -> Result<()> {
    let mut reader = open(source, 1024 * 1024 * 1024)?;
    let mut target = create(dest)?;
    let length = reader.metadata()?.len();
    if io::copy(&mut reader, &mut target)? != length {
        return Err("A setup file changed while being copied.".into());
    }
    target.sync_all()?;
    Ok(())
}

fn create(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)?)
}

pub(super) fn write_intent(path: &Path, data: &[u8]) -> Result<()> {
    let mut file = create(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn read_intent(path: &Path) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    open(path, 16384)?.read_to_end(&mut buf)?;
    Ok(buf)
}

pub(super) fn rename(from: &Path, to: &Path, replace: bool) -> Result<()> {
    let a: Vec<_> = from.as_os_str().encode_wide().chain([0]).collect();
    let b: Vec<_> = to.as_os_str().encode_wide().chain([0]).collect();
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub(super) fn tag() -> Result<String> {
    let mut bytes = [0u8; 16];
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err("Windows could not create a setup transaction identifier.".into());
    }
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

pub(super) fn remove_file(path: &Path) -> Result<()> {
    if exists(path)? {
        drop(open(path, 1024 * 1024 * 1024)?);
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(super) fn remove_empty(path: &Path) -> Result<()> {
    match fs::remove_dir(path) {
        Ok(_) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}
