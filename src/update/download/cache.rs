use super::{hold_ancestors, hold_directory};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::{Path, PathBuf};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE},
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
    },
};

const LEASE: &str = "lease-v1";
const MAGIC: &str = "RiverSwarm Windows update downloads v1\n";
const RECEIPT: &str = "stage-v1";

pub(super) struct Cache {
    base: PathBuf,
    _lease: File,
    _parents: Vec<File>,
}

fn make_directory(path: &Path) -> Result<bool, String> {
    match fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

fn local_file(path: &Path, access: u32, new: bool) -> std::io::Result<File> {
    OpenOptions::new()
        .write(new)
        .access_mode(access)
        .share_mode(0)
        .create_new(new)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn identity(file: &File) -> Result<String, String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if !file.metadata().map_err(|e| e.to_string())?.is_file()
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nNumberOfLinks != 1
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
    {
        return Err("Expected one ordinary, identifiable cache file.".into());
    }
    Ok(format!(
        "{:08x}{:08x}{:08x}{:08x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}

fn only_lease(base: &Path) -> Result<bool, String> {
    for entry in fs::read_dir(base).map_err(|e| e.to_string())? {
        if entry.map_err(|e| e.to_string())?.file_name() != LEASE {
            return Ok(false);
        }
    }
    Ok(true)
}

fn claim(base: &Path) -> Result<File, String> {
    let path = base.join(LEASE);
    let access = GENERIC_READ | GENERIC_WRITE;
    let mut lease = match local_file(&path, access, false) {
        Err(e) if e.kind() == ErrorKind::NotFound && only_lease(base)? => {
            local_file(&path, access, true)
        }
        other => other,
    }
    .map_err(|e| format!("Cannot acquire RiverSwarm download cache: {e}"))?;
    identity(&lease)?;
    let mut value = vec![];
    (&mut lease)
        .take(MAGIC.len() as u64 + 1)
        .read_to_end(&mut value)
        .map_err(|e| e.to_string())?;
    if value != MAGIC.as_bytes() {
        // Only finish an interrupted first initialization in an otherwise empty cache.
        if !MAGIC.as_bytes().starts_with(&value) || !only_lease(base)? {
            return Err("Unrecognized download cache ownership marker.".into());
        }
        lease
            .write_all(&MAGIC.as_bytes()[value.len()..])
            .and_then(|()| lease.sync_all())
            .map_err(|e| e.to_string())?;
    }
    Ok(lease)
}

impl Cache {
    pub fn acquire(local: &Path) -> Result<Self, String> {
        let mut parents = hold_ancestors(local)?;
        let app = local.join("RiverSwarm");
        make_directory(&app)?;
        parents.push(hold_directory(&app)?);
        let base = app.join("UpdateDownloads");
        make_directory(&base)?;
        parents.push(hold_directory(&base)?);
        let lease = claim(&base)?;
        let cache = Self {
            base,
            _lease: lease,
            _parents: parents,
        };
        for entry in fs::read_dir(&cache.base)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let _ = reclaim(&entry.path());
        }
        Ok(cache)
    }

    pub fn create_stage(&self) -> Result<(PathBuf, File, File), String> {
        let mut bytes = [0u8; 16];
        if unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } < 0
        {
            return Err("Cannot generate a unique update staging directory.".into());
        }
        let name = format!("stage-{:032x}", u128::from_ne_bytes(bytes));
        let path = self.base.join(&name);
        fs::create_dir(&path).map_err(|e| e.to_string())?;
        let lock = hold_directory(&path)?;
        let mut receipt =
            local_file(&path.join(RECEIPT), GENERIC_WRITE, true).map_err(|e| e.to_string())?;
        writeln!(receipt, "{MAGIC}{name}")
            .and_then(|()| receipt.sync_all())
            .map_err(|e| e.to_string())?;
        Ok((path, lock, receipt))
    }
}

fn basename(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("RiverSwarm-") else {
        return false;
    };
    [".msi", ".zip", ".msi.cat", ".zip.cat"].iter().any(|ext| {
        rest.strip_suffix(ext)
            .and_then(|s| s.strip_suffix("-windows-x64"))
            .is_some_and(|version| version.len() <= 128 && semver::Version::parse(version).is_ok())
    })
}

pub fn begin(receipt: &mut File, directory: &Path, name: &str) -> Result<File, String> {
    if !basename(name) {
        return Err("Invalid Windows release filename.".into());
    }
    let file = local_file(&directory.join(name), GENERIC_WRITE, true).map_err(|e| e.to_string())?;
    let id = identity(&file)?;
    writeln!(receipt, "{id} {name}")
        .and_then(|()| receipt.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(file)
}

fn mark_deleted(file: &File) -> Result<(), String> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

pub fn reclaim(path: &Path) -> Result<(), String> {
    let stage = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid stage name.")?;
    let id = stage.strip_prefix("stage-").ok_or("Not an update stage.")?;
    if id.len() != 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Not an update stage.".into());
    }
    let dir = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = dir.metadata().map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Invalid stage directory.".into());
    }
    let mut receipt =
        local_file(&path.join(RECEIPT), DELETE | GENERIC_READ, false).map_err(|e| e.to_string())?;
    identity(&receipt)?;
    let mut text = String::new();
    (&mut receipt)
        .take(2049)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > 2048 || !text.ends_with('\n') {
        return Err("Invalid download receipt.".into());
    }
    let lines = text
        .strip_prefix(MAGIC)
        .and_then(|s| s.strip_prefix(stage))
        .and_then(|s| s.strip_prefix('\n'))
        .ok_or("Unrecognized download receipt.")?;
    let mut owned = vec![];
    for row in lines.lines() {
        let (id, name) = row.split_once(' ').ok_or("Invalid download receipt.")?;
        if !basename(name) || id.len() != 40 || owned.len() >= 2 {
            return Err("Invalid download receipt.".into());
        }
        match local_file(&path.join(name), DELETE | FILE_READ_ATTRIBUTES, false) {
            Ok(file) if identity(&file)? == id => owned.push(file),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => return Err("Download staging contents have changed.".into()),
        }
    }
    // Delete through the same exclusive handles used to verify identity. An unknown
    // sibling is left in place and Windows refuses removal of a nonempty directory.
    for file in owned {
        mark_deleted(&file)?;
    }
    mark_deleted(&receipt)?;
    drop(receipt);
    mark_deleted(&dir)
}
