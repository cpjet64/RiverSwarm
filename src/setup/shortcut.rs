//! Shell links are created in a private staging directory. Inspection reads the raw target
//! without activating the shortcut, resolving it, or asking Shell for target file metadata.
use riverswarm::install::Scope;
use std::{
    ffi::{OsStr, OsString, c_void},
    fs::{self, OpenOptions},
    io,
    marker::PhantomData,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, Prefix},
    ptr,
};
use windows_sys::{
    Win32::{
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            GetDriveTypeW, MoveFileW, WIN32_FIND_DATAW,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateGuid, CoCreateInstance,
            CoInitializeEx, CoUninitialize, STGM_READ, STGM_SHARE_DENY_WRITE,
        },
        UI::Shell::{SLGP_RAWPATH, ShellLink},
    },
    core::GUID,
};

type This = *mut c_void;
type SetString = unsafe extern "system" fn(This, *const u16) -> i32;
type GetString = unsafe extern "system" fn(This, *mut u16, i32) -> i32;

// These prefixes are the Windows SDK IUnknown, IShellLinkW and IPersistFile vtables.
// Reserved entries are never invoked. All calls run on one apartment thread.
#[repr(C)]
struct Unknown {
    query_interface: unsafe extern "system" fn(This, *const GUID, *mut This) -> i32,
    _add_ref: usize,
    release: unsafe extern "system" fn(This) -> u32,
}
#[repr(C)]
struct ShellLinkW {
    unknown: Unknown,
    get_path: unsafe extern "system" fn(This, *mut u16, i32, *mut WIN32_FIND_DATAW, u32) -> i32,
    _id_list_and_description: [usize; 4],
    get_working: GetString,
    set_working: SetString,
    get_arguments: GetString,
    set_arguments: SetString,
    _hotkey_and_show: [usize; 4],
    get_icon: unsafe extern "system" fn(This, *mut u16, i32, *mut i32) -> i32,
    set_icon: unsafe extern "system" fn(This, *const u16, i32) -> i32,
    _relative_and_resolve: [usize; 2],
    set_path: SetString,
}
#[repr(C)]
struct PersistFile {
    _unknown: Unknown,
    _get_class_id_and_is_dirty: [usize; 2],
    load: unsafe extern "system" fn(This, *const u16, u32) -> i32,
    save: unsafe extern "system" fn(This, *const u16, i32) -> i32,
}

struct Interface<V>(This, PhantomData<V>);
impl<V> Interface<V> {
    fn from_call(hr: i32, pointer: This, operation: &str) -> Result<Self, String> {
        check(hr, operation)?;
        if pointer.is_null() {
            return Err(format!("{operation} returned an empty interface."));
        }
        Ok(Self(pointer, PhantomData))
    }
    fn vtable(&self) -> &V {
        // Construction pairs the interface ID with its Windows SDK vtable.
        unsafe { &**self.0.cast::<*const V>() }
    }
}
impl<V> Drop for Interface<V> {
    fn drop(&mut self) {
        // IUnknown is the common prefix of both COM interfaces.
        unsafe { ((**self.0.cast::<*const Unknown>()).release)(self.0) };
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn check(hr: i32, operation: &str) -> Result<(), String> {
    if hr < 0 {
        Err(format!("Windows could not {operation} ({hr:#x})."))
    } else {
        Ok(())
    }
}

fn wide(value: &OsStr) -> Result<Vec<u16>, String> {
    let mut text: Vec<_> = value.encode_wide().collect();
    if text.contains(&0) {
        return Err("Unexpected NUL in shortcut path.".into());
    }
    text.push(0);
    Ok(text)
}

struct Link {
    link: Interface<ShellLinkW>,
    file: Interface<PersistFile>,
}

impl Link {
    fn open() -> Result<Self, String> {
        const SHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
        const PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
        let mut raw = ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &ShellLink,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &SHELL_LINK_W,
                &mut raw,
            )
        };
        let link = Interface::<ShellLinkW>::from_call(hr, raw, "create a Windows shell link")?;
        raw = ptr::null_mut();
        let hr =
            unsafe { (link.vtable().unknown.query_interface)(link.0, &PERSIST_FILE, &mut raw) };
        let file = Interface::from_call(hr, raw, "open shortcut persistence")?;
        Ok(Self { link, file })
    }

    fn save(&self, root: &Path, destination: &Path) -> Result<(), String> {
        let target = wide(root.join("riverswarm-desktop.exe").as_os_str())?;
        let root = wide(root.as_os_str())?;
        let destination = wide(destination.as_os_str())?;
        let link = self.link.vtable();
        unsafe {
            check(
                (link.set_path)(self.link.0, target.as_ptr()),
                "set the shortcut target",
            )?;
            check(
                (link.set_working)(self.link.0, root.as_ptr()),
                "set the working directory",
            )?;
            check(
                (link.set_icon)(self.link.0, target.as_ptr(), 0),
                "set the shortcut icon",
            )?;
            check(
                (self.file.vtable().save)(self.file.0, destination.as_ptr(), 0),
                "save the shortcut",
            )
        }
    }

    fn load(&self, path: &Path) -> Result<(), String> {
        let path = wide(path.as_os_str())?;
        let hr = unsafe {
            (self.file.vtable().load)(
                self.file.0,
                path.as_ptr(),
                STGM_READ | STGM_SHARE_DENY_WRITE,
            )
        };
        check(hr, "read the shortcut")
    }

    fn matches(&self, expected: &Path) -> Result<bool, String> {
        let mut path = [0u16; 260];
        let link = self.link.vtable();
        let hr = unsafe {
            (link.get_path)(
                self.link.0,
                path.as_mut_ptr(),
                path.len() as i32,
                ptr::null_mut(),
                SLGP_RAWPATH as u32,
            )
        };
        check(hr, "read the stored shortcut target")?;
        let Some(end) = path.iter().position(|&ch| ch == 0) else {
            return Ok(false);
        };
        if hr != 0 || !OsString::from_wide(&path[..end]).eq_ignore_ascii_case(expected.as_os_str())
        {
            return Ok(false);
        }
        // A customized link that launches a command with arguments belongs to its creator.
        let mut arguments = [0u16; 2];
        let hr = unsafe { (link.get_arguments)(self.link.0, arguments.as_mut_ptr(), 2) };
        check(hr, "read shortcut arguments")?;
        Ok(arguments[0] == 0)
    }
}

fn with_link<T: Send>(action: impl FnOnce(&Link) -> Result<T, String> + Send) -> Result<T, String> {
    std::thread::scope(|threads| {
        let worker = std::thread::Builder::new()
            .spawn_scoped(threads, move || {
                check(
                    unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) },
                    "initialize the shortcut apartment",
                )?;
                let _apartment = Apartment;
                action(&Link::open()?)
            })
            .map_err(|e| e.to_string())?;
        worker
            .join()
            .map_err(|_| "The Windows shortcut worker stopped.")?
    })
}

fn check_local(path: &Path) -> Result<(), String> {
    const DRIVE_FIXED: u32 = 3;
    if path.components().any(|item| item == Component::ParentDir) {
        return Err("Unexpected parent component in shortcut path.".into());
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err("Expected an absolute local shortcut path.".into());
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) if path.is_absolute() => drive,
        _ => return Err("Expected a local drive for the shortcut.".into()),
    };
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err("Shortcuts require a local fixed drive.".into());
    }
    // Check from the volume toward the leaf. Never traverse a redirected ancestor.
    for item in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(item) {
            Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err("Refusing a redirected shortcut path.".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

pub(super) fn create(scope: Scope, path: &Path) -> Result<(), String> {
    let root = scope.directory()?;
    let parent = path.parent().ok_or("Missing shortcut staging directory.")?;
    check_local(path)?;
    check_local(&root.join("riverswarm-desktop.exe"))?;
    let destination = wide(path.as_os_str())?;
    let mut id = GUID::from_u128(0);
    check(
        unsafe { CoCreateGuid(&mut id) },
        "allocate a shortcut staging name",
    )?;
    let stage = parent.join(format!(
        ".riverswarm-link-{:08x}-{:04x}-{:04x}-{:016x}",
        id.data1,
        id.data2,
        id.data3,
        u64::from_be_bytes(id.data4)
    ));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let temporary = stage.join("RiverSwarm.lnk");
    let result = with_link(|link| {
        link.save(&root, &temporary)?;
        // Publish only a link a subsequent uninstall will recognize. Shell can
        // serialize some targets differently from the literal supplied to SetPath.
        let reader = Link::open()?;
        reader.load(&temporary)?;
        if !reader.matches(&root.join("riverswarm-desktop.exe"))? {
            return Err("Windows could not preserve the installation's shortcut target.".into());
        }
        Ok(())
    })
    .and_then(|()| {
        let from = wide(temporary.as_os_str())?;
        // MoveFileW on the same volume is a no-replace rename, including under contention.
        if unsafe { MoveFileW(from.as_ptr(), destination.as_ptr()) } == 0 {
            Err(io::Error::last_os_error().to_string())
        } else {
            Ok(())
        }
    });
    if result.is_err() {
        match fs::remove_file(&temporary) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(format!("Could not clean up shortcut staging: {e}"));
            }
            _ => {}
        }
    }
    fs::remove_dir(stage).map_err(|e| e.to_string())?;
    result
}

pub(super) fn owned(scope: Scope, path: &Path) -> Result<bool, String> {
    check_local(path)?;
    let held = match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result.map_err(|e| e.to_string())?,
    };
    let info = held.metadata().map_err(|e| e.to_string())?;
    if !info.is_file()
        || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(76..=1_048_576).contains(&info.len())
    {
        return Ok(false);
    }
    let expected = scope.directory()?.join("riverswarm-desktop.exe");
    with_link(|link| {
        link.load(path)?;
        link.matches(&expected)
    })
}

#[cfg(test)]
#[path = "shortcut_tests.rs"]
mod tests;
