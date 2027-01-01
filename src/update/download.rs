use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::{
    ffi::OsStringExt,
    fs::{MetadataExt, OpenOptionsExt},
};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

use super::release::Asset;

fn local_data() -> Result<PathBuf, String> {
    let mut path = null_mut();
    if unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut path) } < 0
        || path.is_null()
    {
        return Err("Cannot locate the user's local application data.".into());
    }
    let mut len = 0;
    while unsafe { *path.add(len) } != 0 {
        len += 1;
    }
    let name = OsString::from_wide(unsafe { std::slice::from_raw_parts(path, len) });
    unsafe { CoTaskMemFree(path.cast()) };
    Ok(name.into())
}

fn hold_directory(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .map_err(|e| format!("Cannot lock update staging directory: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("A staging directory is redirected.".into());
    }
    Ok(file)
}

fn hold_ancestors(path: &Path) -> Result<Vec<File>, String> {
    if !path.is_absolute()
        || !matches!(path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("Updates require a local staging directory.".into());
    }
    let ancestors: Vec<_> = path.ancestors().collect();
    ancestors.into_iter().rev().map(hold_directory).collect()
}

pub struct Downloads {
    directory: PathBuf,
    files: Vec<PathBuf>,
    directory_lock: Option<File>,
    _parents: Vec<File>,
}

impl Downloads {
    pub fn create() -> Result<Self, String> {
        let base = local_data()?;
        let parents = hold_ancestors(&base)?;
        let mut random = [0; 16];
        if unsafe {
            BCryptGenRandom(
                null_mut(),
                random.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } < 0
        {
            return Err("Cannot initialize private update staging.".into());
        }
        let directory = base.join(format!(
            ".riverswarm-download-{:032x}",
            u128::from_ne_bytes(random)
        ));
        fs::create_dir(&directory).map_err(|e| e.to_string())?;
        let lock = match hold_directory(&directory) {
            Ok(f) => f,
            Err(e) => {
                let _ = fs::remove_dir(&directory);
                return Err(e);
            }
        };
        Ok(Self {
            directory,
            files: vec![],
            directory_lock: Some(lock),
            _parents: parents,
        })
    }

    pub fn fetch(&mut self, asset: &Asset) -> Result<PathBuf, String> {
        // Only validated, locally constructed release basenames are accepted.
        if !asset
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
            || !asset.name.starts_with("RiverSwarm-")
        {
            return Err("Invalid update filename.".into());
        }
        let path = self.directory.join(&asset.name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)
            .map_err(|e| e.to_string())?;
        self.files.push(path.clone());
        if super::transport::download(&asset.url, &mut file, asset.size)? != asset.size {
            return Err("Downloaded release file is incomplete.".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        let digest = format!("sha256:{}", file_sha256(&path)?);
        if asset.digest.as_deref() != Some(&digest) {
            return Err("Downloaded release SHA-256 differs from GitHub.".into());
        }
        Ok(path)
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        for path in &self.files {
            let _ = fs::remove_file(path);
        }
        self.directory_lock.take();
        let _ = fs::remove_dir(&self.directory);
    }
}

pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| e.to_string())?;
    let m = file.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Cannot hash a redirected file.".into());
    }
    let mut hash = Sha256::new();
    let mut chunk = [0u8; 65536];
    loop {
        let count = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        hash.update(&chunk[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
