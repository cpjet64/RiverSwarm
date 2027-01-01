use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::Read,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, Prefix},
};

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle, QueryDosDeviceW,
};

fn error_path(path: &Path, reason: impl std::fmt::Display) -> String {
    format!("Cannot verify updater path {} ({reason}).", path.display())
}

pub(super) fn plain_component(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    !matches!(bytes.last(), None | Some(b'.' | b' '))
        && !bytes.iter().any(|b| *b < 32 || b"<>:\"|?*".contains(b))
}

pub(super) struct HeldFiles {
    handles: Vec<File>,
}

impl HeldFiles {
    pub(super) fn lock_root(root: &Path) -> Result<Self, String> {
        if root.parent().is_none() {
            return Err("Updater requires an application directory below the drive root.".into());
        }
        Self::lock_file_parent(root)
    }

    pub(super) fn lock_file_parent(root: &Path) -> Result<Self, String> {
        let mut held = Self {
            handles: Vec::new(),
        };
        let mut components = root.components();
        let drive = match components.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
                _ => return Err("Updater requires a local Windows drive.".into()),
            },
            _ => return Err("Updater requires an absolute package path.".into()),
        };
        if components.next() != Some(Component::RootDir) {
            return Err("Updater requires an absolute package path.".into());
        }
        if !components.all(|part| matches!(part, Component::Normal(name) if plain_component(name)))
        {
            return Err("Updater refuses a relative or ambiguous path component.".into());
        }
        check_local_volume(drive)?;
        let mut directories = root.ancestors().collect::<Vec<_>>();
        directories.reverse();
        for directory in directories {
            held.hold_directory(directory)?;
        }
        Ok(held)
    }

    pub(super) fn hold_directory(&mut self, path: &Path) -> Result<(), String> {
        // An attributes-only handle does not take part in Windows sharing checks.
        // Holding directory data access without delete sharing denies renames.
        // Write sharing is required for normal renames of files inside the directory.
        let file = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| error_path(path, e))?;
        let info = file.metadata().map_err(|e| error_path(path, e))?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !info.is_dir() {
            return Err(error_path(path, "expected a plain directory"));
        }
        self.handles.push(file);
        Ok(())
    }

    pub(super) fn hold_file(&mut self, path: &Path, limit: usize) -> Result<Vec<u8>, String> {
        let (file, size) = self.lock_file(path, limit)?;
        let mut data = Vec::with_capacity(size);
        file.take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| error_path(path, e))?;
        if data.len() != size {
            return Err(error_path(path, "file length changed while opening"));
        }
        Ok(data)
    }

    pub(super) fn hold_digest(&mut self, path: &Path, limit: usize) -> Result<[u8; 32], String> {
        let (file, _) = self.lock_file(path, limit)?;
        super::digest::sha256(file.take(limit as u64 + 1))
    }

    pub(super) fn lock_file(
        &mut self,
        path: &Path,
        limit: usize,
    ) -> Result<(&mut File, usize), String> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| error_path(path, e))?;
        let info = file.metadata().map_err(|e| error_path(path, e))?;
        if !info.is_file()
            || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.len() > limit as u64
        {
            return Err(error_path(path, "expected a bounded plain file"));
        }
        let mut identity = BY_HANDLE_FILE_INFORMATION::default();
        // The File owns a live handle and identity is a writable result buffer.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut identity) } == 0
            || identity.nNumberOfLinks != 1
        {
            return Err(error_path(
                path,
                "file identity is unavailable or shared by hard links",
            ));
        }
        self.handles.push(file);
        Ok((
            self.handles.last_mut().expect("just stored the file"),
            info.len() as usize,
        ))
    }
}

fn check_local_volume(letter: u8) -> Result<(), String> {
    let drive = [letter as u16, ':' as u16, 0];
    let mut targets = [0u16; 1024];
    // The drive identifier is NUL terminated. Only the first current mapping
    // is active; Windows can return obsolete mappings after it.
    let count =
        unsafe { QueryDosDeviceW(drive.as_ptr(), targets.as_mut_ptr(), targets.len() as u32) };
    let current = targets
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(targets.len());
    let target = OsString::from_wide(&targets[..current]);
    if count == 0
        || !target
            .to_string_lossy()
            .starts_with(r"\Device\HarddiskVolume")
    {
        return Err("Updater requires a local volume without a redirected drive mapping.".into());
    }
    Ok(())
}
