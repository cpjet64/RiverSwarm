//! Keep the updater process image outside the package it replaces.
#[path = "cache.rs"]
mod cache;

use cache::{Cache, PREFIX, digest, regular};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE},
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FileDispositionInfo, MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileInformationByHandle,
    },
};

pub struct StagedHelper {
    path: PathBuf,
    _image: File,
    _cache: Cache,
}

impl StagedHelper {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn hex_id() -> io::Result<String> {
    let mut key = [0u8; 16];
    if unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            key.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(io::Error::other(
            "Cannot create a private updater staging name.",
        ));
    }
    Ok(format!("{:032x}", u128::from_le_bytes(key)))
}

fn publish_copy(mut source: &File, dir: &Path, dest: &Path) -> io::Result<()> {
    let staged = dir.join(format!(".copy-{}.tmp", hex_id()?));
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .share_mode(0)
        .open(&staged)?;
    let result = (|| {
        source.rewind()?;
        io::copy(&mut source, &mut output)?;
        output.sync_all()
    })();
    if let Err(err) = result {
        // Mark only the exact newly opened object for deletion.
        remove_open(&output);
        return Err(err);
    }
    drop(output);
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    // Do not replace a concurrent stager's copy. The caller verifies either winner.
    if unsafe {
        MoveFileExW(
            wide(&staged).as_ptr(),
            wide(dest).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        let err = io::Error::last_os_error();
        fs::remove_file(&staged)?;
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Ok(())
}

fn remove_open(file: &File) {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        );
    }
}

fn prune_old(cache: &Cache, current: &Path) {
    use std::os::windows::fs::MetadataExt;
    let Ok(entries) = fs::read_dir(&cache.path) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.path() == current {
            continue;
        }
        let name = entry.file_name();
        let Some(digest_in_name) = name
            .to_str()
            .and_then(|s| s.strip_prefix(PREFIX))
            .and_then(|s| s.strip_suffix(".exe"))
        else {
            continue;
        };
        if digest_in_name.len() != 64 || !digest_in_name.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(file) = OpenOptions::new()
            .read(true)
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(entry.path())
        else {
            continue;
        };
        let Ok(meta) = file.metadata() else { continue };
        if meta.is_file()
            && meta.len() <= cache::LIMIT
            && meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                == 0
            && digest(&file).ok().as_deref() == Some(digest_in_name)
        {
            // Live images and concurrent staging guards prevent deletion.
            remove_open(&file);
        }
    }
}

fn stage_in(entry: &Path, cache: Cache) -> io::Result<StagedHelper> {
    let source = regular(entry)?;
    let expected = digest(&source)?;
    let path = cache.named(&expected);
    let image = match regular(&path) {
        Ok(image) => image,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            publish_copy(&source, &cache.path, &path)?;
            regular(&path)?
        }
        Err(err) => return Err(err),
    };
    if cache::same_path(entry, &path)? || digest(&image)? != expected {
        return Err(io::Error::other(
            "The staged updater differs from its verified package image.",
        ));
    }
    prune_old(&cache, &path);
    Ok(StagedHelper {
        path,
        _image: image,
        _cache: cache,
    })
}

/// Call while the authenticated package entry is locked by the native trust verifier.
pub fn stage(entry: &Path) -> Result<StagedHelper, String> {
    if entry.file_name().and_then(|s| s.to_str()) != Some("riverswarm-update.exe") {
        return Err("Unexpected updater entry point.".into());
    }
    let cache = Cache::open(true).map_err(|e| e.to_string())?;
    stage_in(entry, cache).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
