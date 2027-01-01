use std::{
    ffi::{OsStr, c_void},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    ptr,
};

#[repr(C)]
struct SecurityAttributes {
    size: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        input: *const u16,
        revision: u32,
        output: *mut *mut c_void,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateDirectoryW(path: *const u16, security: *const SecurityAttributes) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn MoveFileExW(source: *const u16, dest: *const u16, flags: u32) -> i32;
    fn ReplaceFileW(
        dest: *const u16,
        replacement: *const u16,
        backup: *const u16,
        flags: u32,
        exclude: *mut c_void,
        reserved: *mut c_void,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateGuid(guid: *mut [u8; 16]) -> i32;
}

pub(super) fn wide(input: &OsStr) -> Result<Vec<u16>, String> {
    let mut data: Vec<_> = input.encode_wide().collect();
    if data.contains(&0) {
        return Err("Unexpected NUL character in path.".into());
    }
    data.push(0);
    Ok(data)
}

fn last_error() -> String {
    io::Error::last_os_error().to_string()
}

pub(super) fn with_unique_name(root: &Path, label: &str) -> Result<PathBuf, String> {
    let mut guid = [0u8; 16];
    // CoCreateGuid writes exactly 16 bytes; it does not retain the pointer.
    if unsafe { CoCreateGuid(&mut guid) } != 0 {
        return Err("Unable to allocate a transaction identifier.".into());
    }
    Ok(root.join(format!("{label}-{:032x}", u128::from_le_bytes(guid))))
}

pub(super) fn private_dir(path: &Path) -> Result<(), String> {
    let name = wide(path.as_os_str())?;
    // Grant the owner and SYSTEM full access. Child files inherit the protected DACL.
    let sddl = wide(OsStr::new("D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)"))?;
    let mut descriptor = ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(last_error());
        }
        let sa = SecurityAttributes {
            size: size_of::<SecurityAttributes>() as u32,
            descriptor,
            inherit: 0,
        };
        let result = CreateDirectoryW(name.as_ptr(), &sa);
        let error = if result == 0 {
            Some(last_error())
        } else {
            None
        };
        LocalFree(descriptor);
        error.map_or(Ok(()), Err)
    }
}

pub(super) fn plain(path: &Path) -> Result<(), String> {
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(m) if m.file_attributes() & 0x400 != 0 => {
                return Err(format!("Refusing reparse point {}", part.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

pub(super) fn exists(path: &Path) -> Result<bool, String> {
    plain(path)?;
    path.try_exists().map_err(|e| e.to_string())
}

pub(super) fn lock_directory(path: &Path) -> Result<File, String> {
    plain(path)?;
    let file = OpenOptions::new()
        .access_mode(0x80)
        .share_mode(3)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
        .map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
        return Err("Expected a plain directory.".into());
    }
    Ok(file)
}

pub(super) fn package_lock(root: &Path) -> Result<File, String> {
    let path = root.join(".riverswarm-session.lock");
    plain(&path)?;
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(0)
        .custom_flags(0x00200000)
        .open(&path)
        .map_err(|e| format!("RiverSwarm update lock unavailable: {e}"))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err("Unexpected update lock entry.".into());
    }
    Ok(f)
}

pub(super) fn copy_new(from: &Path, to: &Path) -> Result<(), String> {
    plain(from)?;
    plain(to)?;
    let mut input = File::open(from).map_err(|e| e.to_string())?;
    let mut output = File::create_new(to).map_err(|e| e.to_string())?;
    io::copy(&mut input, &mut output).map_err(|e| e.to_string())?;
    output.sync_all().map_err(|e| e.to_string())
}

pub(super) fn write_new(path: &Path, text: &str) -> Result<(), String> {
    plain(path)?;
    let mut f = File::create_new(path).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())
}

pub(super) fn read_record(path: &Path) -> Result<String, String> {
    plain(path)?;
    let mut out = String::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take(513)
        .read_to_string(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > 512 {
        return Err("Oversized update transaction record.".into());
    }
    Ok(out)
}

pub(super) fn rename_new(from: &Path, to: &Path) -> Result<(), String> {
    plain(from)?;
    plain(to)?;
    let (from, to) = (wide(from.as_os_str())?, wide(to.as_os_str())?);
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 8) } == 0 {
        return Err(last_error());
    }
    Ok(())
}

pub(super) fn replace(dest: &Path, source: &Path, backup: &Path) -> Result<(), String> {
    for path in [dest, source, backup] {
        plain(path)?;
    }
    if exists(backup)? {
        return Err("Unexpected transaction backup.".into());
    }
    let (dest, src, old) = (
        wide(dest.as_os_str())?,
        wide(source.as_os_str())?,
        wide(backup.as_os_str())?,
    );
    if unsafe {
        ReplaceFileW(
            dest.as_ptr(),
            src.as_ptr(),
            old.as_ptr(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(last_error());
    }
    Ok(())
}
