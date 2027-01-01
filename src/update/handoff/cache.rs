use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

pub(super) const PREFIX: &str = "riverswarm-update-";
pub(super) const LIMIT: u64 = 64 * 1024 * 1024;

pub(super) struct Cache {
    pub path: PathBuf,
    _directories: Vec<File>,
}

fn local_app_data() -> io::Result<PathBuf> {
    let mut data = ptr::null_mut();
    // The known-folder API supplies a NUL-terminated string allocated by COM.
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, ptr::null_mut(), &mut data) };
    if hr < 0 || data.is_null() {
        if !data.is_null() {
            unsafe { CoTaskMemFree(data.cast()) };
        }
        return Err(io::Error::other(
            "Cannot locate the current user's LocalAppData.",
        ));
    }
    let value = unsafe {
        let mut size = 0;
        while *data.add(size) != 0 {
            size += 1;
        }
        let name = OsString::from_wide(std::slice::from_raw_parts(data, size));
        CoTaskMemFree(data.cast());
        name
    };
    Ok(PathBuf::from(value))
}

fn directory(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::MetadataExt;
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let metadata = handle.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(
            "The updater cache requires ordinary local directories.",
        ));
    }
    Ok(handle)
}

impl Cache {
    pub fn open(create: bool) -> io::Result<Self> {
        Self::under(&local_app_data()?, create)
    }

    pub fn under(base: &Path, create: bool) -> io::Result<Self> {
        let mut path = base.to_path_buf();
        let mut locks = vec![directory(&path)?];
        for part in ["RiverSwarm", "UpdateEngine"] {
            path.push(part);
            if create
                && let Err(err) = fs::create_dir(&path)
                && err.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(err);
            }
            locks.push(directory(&path)?);
        }
        Ok(Self {
            path,
            _directories: locks,
        })
    }

    pub fn named(&self, digest: &str) -> PathBuf {
        self.path.join(format!("{PREFIX}{digest}.exe"))
    }
}

pub(super) fn regular(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::MetadataExt;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.len() == 0
        || metadata.len() > LIMIT
    {
        return Err(io::Error::other("Invalid updater image."));
    }
    Ok(file)
}

pub(super) fn digest(mut file: &File) -> io::Result<String> {
    use std::io::Seek;
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32768];
    loop {
        let size = file.read(&mut buf)?;
        if size == 0 {
            break;
        }
        hash.update(&buf[..size]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn same_path(left: &Path, right: &Path) -> io::Result<bool> {
    Ok(left.canonicalize()? == right.canonicalize()?)
}
