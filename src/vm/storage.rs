//! VM names never participate in paths. One file lock covers the entire run,
//! including engine startup, shutdown, and the final database update.
use super::{MIB, Vm};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

pub(super) fn home() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("RIVERSWARM_HOME") {
        return Ok(path.into());
    }
    let required = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| format!("Set {key} or RIVERSWARM_HOME to a private absolute path."))
    };
    let base = if cfg!(windows) {
        required("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        required("HOME")?.join("Library/Application Support")
    } else if let Some(path) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        path.into()
    } else {
        required("HOME")?.join(".local/share")
    };
    Ok(base.join("RiverSwarm/VMs"))
}

pub(super) fn validate_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Use an absolute local path without '..' components.".into());
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return Err("An absolute drive path is required.".into());
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            || path.components().any(|c| {
                matches!(c, Component::Normal(n)
                if n.to_string_lossy().contains(':') || n.to_string_lossy().ends_with([' ', '.']))
            })
        {
            return Err(
                "Network, device, ambiguous and alternate-stream paths are unsupported.".into(),
            );
        }
    }
    Ok(())
}

fn plain(path: &Path, directory: bool) -> io::Result<()> {
    let info = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("Refusing a reparse point."));
        }
    }
    if (directory && !info.is_dir()) || (!directory && !info.is_file()) {
        return Err(io::Error::other("Unexpected file type or symbolic link."));
    }
    Ok(())
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let info = file.metadata()?;
    if info.nlink() != 1 {
        return Err(io::Error::other("Refusing a hard-linked file."));
    }
    Ok(format!("{}:{}", info.dev(), info.ino()))
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The file remains open. The API fills exactly one information structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.nNumberOfLinks != 1 {
        return Err(io::Error::other("Refusing a hard-linked file."));
    }
    Ok(format!(
        "{}:{}:{}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

#[cfg(windows)]
fn sparse(file: &File) -> io::Result<()> {
    use std::{os::windows::io::AsRawHandle, ptr};
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE};
    // Only the new empty disk is marked sparse. FSCTL_SET_SPARSE needs no buffers.
    let mut returned = 0;
    if unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            ptr::null(),
            0,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn single_database_file(path: &Path) -> io::Result<()> {
    // Never open a second descriptor just for inspection. Closing it could
    // release this process's existing SQLite record locks on Unix.
    use std::os::unix::fs::MetadataExt;
    if fs::symlink_metadata(path)?.nlink() != 1 {
        return Err(io::Error::other("Refusing a hard-linked database file."));
    }
    Ok(())
}

#[cfg(windows)]
fn single_database_file(path: &Path) -> io::Result<()> {
    identity(&File::open(path)?)?;
    Ok(())
}

pub(super) fn prepare(root: &Path) -> Result<PathBuf, String> {
    validate_path(root)?;
    if root.parent().is_none() {
        return Err("Choose a private folder within a local volume for the VM library.".into());
    }
    let machines = root.join("machines");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    for dir in [root, machines.as_path()] {
        builder
            .recursive(true)
            .create(dir)
            .and_then(|()| plain(dir, true))
            .map_err(|e| format!("VM library directory {}: {e}", dir.display()))?;
    }
    for suffix in ["", "-journal", "-shm", "-wal"] {
        let path = root.join(format!("library.sqlite3{suffix}"));
        match plain(&path, false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            check => check
                .and_then(|_| single_database_file(&path))
                .map_err(|e| format!("Unsafe VM database file {}: {e}", path.display()))?,
        };
    }
    Ok(machines)
}

pub(super) fn valid_id(id: &str) -> Result<(), String> {
    if id.len() != 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Expected a 32-character lowercase hexadecimal VM ID.".into());
    }
    Ok(())
}

pub(super) struct Disk {
    dir: PathBuf,
    id: String,
    bytes: u64,
}

impl Disk {
    pub fn new(machines: &Path, vm: &Vm) -> Result<Self, String> {
        valid_id(&vm.id)?;
        let bytes = vm.disk_mib.checked_mul(MIB).ok_or("Invalid disk size.")?;
        plain(machines, true).map_err(|e| format!("VM directory: {e}"))?;
        Ok(Self {
            dir: machines.join(&vm.id),
            id: vm.id.clone(),
            bytes,
        })
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("disk.raw")
    }

    fn marker(&self, disk: &File) -> io::Result<String> {
        if disk.metadata()?.len() != self.bytes {
            return Err(io::Error::other("VM disk length changed."));
        }
        Ok(format!(
            "RiverSwarm v1 {} {} {}\n",
            self.id,
            self.bytes,
            identity(disk)?
        ))
    }

    pub fn create(&self) -> io::Result<()> {
        fs::create_dir(&self.dir)?;
        let disk = File::create_new(self.path())?;
        let owner = self.dir.join("owner");
        let result = (|| {
            #[cfg(windows)]
            sparse(&disk)?;
            disk.set_len(self.bytes)?;
            disk.sync_all()?;
            let marker = self.marker(&disk)?;
            let mut lease = File::create_new(&owner)?;
            lease.write_all(marker.as_bytes())?;
            lease.sync_all()
        })();
        drop(disk);
        if result.is_err() {
            let _ = fs::remove_file(self.path());
            let _ = fs::remove_dir(&self.dir);
        }
        result
    }

    /// None means another manager still has the exclusive lease.
    pub fn try_acquire(&self) -> io::Result<Option<File>> {
        plain(&self.dir, true)?;
        let owner = self.dir.join("owner");
        plain(&owner, false)?;
        let mut lease = File::options().read(true).write(true).open(owner)?;
        identity(&lease)?;
        match lease.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
            Ok(()) => {}
        }
        let mut text = String::new();
        Read::by_ref(&mut lease)
            .take(256)
            .read_to_string(&mut text)?;
        let disk = self.path();
        let staged = self.dir.join("removing.raw");
        // If a deletion was interrupted before the metadata commit, the row
        // still exists. Restore only that exact disk, under the exclusive lock.
        let restore =
            matches!(fs::symlink_metadata(&disk), Err(e) if e.kind() == io::ErrorKind::NotFound);
        let current = if restore { &staged } else { &disk };
        plain(current, false)?;
        if text != self.marker(&File::open(current)?)? {
            return Err(io::Error::other(
                "VM disk identity does not match its owner record.",
            ));
        }
        if restore {
            fs::rename(staged, disk)?;
        }
        Ok(Some(lease))
    }

    pub fn acquire(&self) -> Result<File, String> {
        self.try_acquire()
            .map_err(|e| format!("Cannot verify the VM disk: {e}"))?
            .ok_or_else(|| "VM is in use by another process.".into())
    }

    pub fn stage_delete(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.dir)? {
            let name = entry?.file_name();
            if name != "owner" && name != "disk.raw" {
                return Err(io::Error::other(
                    "Unexpected file in the VM directory. No files removed.",
                ));
            }
        }
        fs::rename(self.path(), self.dir.join("removing.raw"))
    }

    pub fn finish_delete(&self) -> io::Result<()> {
        fs::remove_file(self.dir.join("removing.raw"))?;
        fs::remove_file(self.dir.join("owner"))?;
        fs::remove_dir(&self.dir)
    }
}
