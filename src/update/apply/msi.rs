//! Native installed-edition registration, package identity and installer handoff.
//! The caller holds the already authenticated package read-only until this call returns.
#![cfg(all(windows, target_arch = "x86_64"))]

use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{
    ffi::{OsStr, OsString, c_void},
    fs::OpenOptions,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
};

const REGISTRATION: &str = r"Software\RiverSwarm\Installer";
const FAMILY: &str = "{A4316532-59F4-4740-90EA-B1EE4DB5C493}";
const KEY_READ_VALUE_64: u32 = 0x0001 | 0x0100;
const HKCU: isize = 0x80000001u32 as i32 as isize;
const FILE_SHARE_READ: u32 = 1;
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: isize,
        sub: *const u16,
        options: u32,
        access: u32,
        out: *mut isize,
    ) -> i32;
    fn RegGetValueW(
        key: isize,
        sub: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        bytes: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, chars: u32) -> u32;
    fn GetFileInformationByHandleEx(
        handle: *mut c_void,
        class: i32,
        result: *mut c_void,
        size: u32,
    ) -> i32;
}

fn wide(s: &OsStr) -> Result<Vec<u16>, String> {
    let mut v: Vec<_> = s.encode_wide().collect();
    if v.contains(&0) {
        return Err("Unexpected NUL in Windows string".into());
    }
    v.push(0);
    Ok(v)
}

struct Key(isize);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(subkey: &str) -> Result<Option<Self>, String> {
        let subkey = wide(subkey.as_ref())?;
        let mut key = 0;
        let rc = unsafe { RegOpenKeyExW(HKCU, subkey.as_ptr(), 0, KEY_READ_VALUE_64, &mut key) };
        match rc {
            0 => Ok(Some(Self(key))),
            2 | 3 => Ok(None), // ERROR_FILE_NOT_FOUND / ERROR_PATH_NOT_FOUND
            _ => Err(format!(
                "Cannot read RiverSwarm installer registration ({rc})"
            )),
        }
    }

    fn string(&self, name: &str) -> Result<OsString, String> {
        let name_w = wide(name.as_ref())?;
        let mut buffer = vec![0u16; 32768];
        let mut bytes = (buffer.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                self.0,
                null(),
                name_w.as_ptr(),
                2, /* RRF_RT_REG_SZ */
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc != 0 || bytes < 4 || !bytes.is_multiple_of(2) || bytes as usize > buffer.len() * 2 {
            return Err(format!(
                "Invalid installer registration value {name} ({rc})"
            ));
        }
        let (last, value) = buffer[..bytes as usize / 2].split_last().unwrap();
        if *last != 0 || value.contains(&0) {
            return Err(format!("Malformed installer registration value {name}"));
        }
        Ok(OsString::from_wide(value))
    }
}

#[derive(Default, PartialEq)]
#[repr(C)]
struct DirectoryId {
    volume: u64,
    id: [u8; 16],
}

fn directory_id(path: &Path) -> Result<DirectoryId, String> {
    let file = OpenOptions::new()
        .access_mode(0x80 /* FILE_READ_ATTRIBUTES */)
        .custom_flags(0x02000000 /* FILE_FLAG_BACKUP_SEMANTICS */)
        .open(path)
        .map_err(|e| format!("Cannot open installer directory: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_dir() {
        return Err("Installer directory is not a directory".into());
    }
    let mut result = DirectoryId::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18, /* FileIdInfo */
            (&raw mut result).cast(),
            size_of::<DirectoryId>() as u32,
        )
    };
    if ok == 0 || result.id == [0; 16] {
        return Err("Cannot establish installer directory identity".into());
    }
    Ok(result)
}

fn match_registration(
    root: &Path,
    installed: bool,
    version: &str,
    registration: Option<(&Path, &OsStr)>,
) -> Result<(), String> {
    let Some((directory, reg_version)) = registration else {
        return if installed {
            Err("Installed package has no installer registration".into())
        } else {
            Ok(())
        };
    };
    if !directory.is_absolute() || !root.is_absolute() {
        return Err("Installation directory must be absolute".into());
    }
    let same = directory_id(root)? == directory_id(directory)?;
    if same != installed {
        return Err("Package edition disagrees with the registered installer directory".into());
    }
    if installed && reg_version != OsStr::new(version) {
        return Err("Installed version disagrees with the signed package".into());
    }
    Ok(())
}

pub(super) fn check_registration(
    root: &Path,
    installed: bool,
    version: &str,
) -> Result<(), String> {
    let Some(key) = Key::open(REGISTRATION)? else {
        return match_registration(root, installed, version, None);
    };
    let directory = key.string("Directory")?;
    let reg_version = key.string("Version")?;
    match_registration(
        root,
        installed,
        version,
        Some((Path::new(&directory), &reg_version)),
    )
}

type OpenDb = unsafe extern "system" fn(*const u16, *const u16, *mut u32) -> u32;
type OpenView = unsafe extern "system" fn(u32, *const u16, *mut u32) -> u32;
type Execute = unsafe extern "system" fn(u32, u32) -> u32;
type Fetch = unsafe extern "system" fn(u32, *mut u32) -> u32;
type RecordString = unsafe extern "system" fn(u32, u32, *mut u16, *mut u32) -> u32;
type OpenSummary = unsafe extern "system" fn(u32, *const u16, u32, *mut u32) -> u32;
type SummaryProperty =
    unsafe extern "system" fn(u32, u32, *mut u32, *mut i32, *mut c_void, *mut u16, *mut u32) -> u32;
type Close = unsafe extern "system" fn(u32) -> u32;

struct Msi {
    open: OpenDb,
    view: OpenView,
    execute: Execute,
    fetch: Fetch,
    text: RecordString,
    summary: OpenSummary,
    summary_property: SummaryProperty,
    close: Close,
    _dll: Library,
}

impl Msi {
    fn load() -> Result<Self, String> {
        // Search System32 exclusively. A portable directory can contain unrelated local DLLs.
        unsafe {
            let dll = Library::load_with_flags("msi.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|e| format!("Cannot load Windows Installer: {e}"))?;
            Ok(Self {
                open: symbol(&dll, b"MsiOpenDatabaseW\0")?,
                view: symbol(&dll, b"MsiDatabaseOpenViewW\0")?,
                execute: symbol(&dll, b"MsiViewExecute\0")?,
                fetch: symbol(&dll, b"MsiViewFetch\0")?,
                text: symbol(&dll, b"MsiRecordGetStringW\0")?,
                summary: symbol(&dll, b"MsiGetSummaryInformationW\0")?,
                summary_property: symbol(&dll, b"MsiSummaryInfoGetPropertyW\0")?,
                close: symbol(&dll, b"MsiCloseHandle\0")?,
                _dll: dll,
            })
        }
    }

    fn handle(&self, op: &str, f: impl FnOnce(*mut u32) -> u32) -> Result<Handle<'_>, String> {
        let mut id = 0;
        success(op, f(&mut id))?;
        Ok(Handle { id, api: self })
    }

    fn read_property(&self, database: u32, key: &'static str) -> Result<String, String> {
        // All SQL identifiers/keys are internal constants. No path, version or package data enters SQL.
        let sql = format!("SELECT `Value` FROM `Property` WHERE `Property`='{key}'");
        let sql = wide(sql.as_ref())?;
        let view = self.handle("open MSI property view", |out| unsafe {
            (self.view)(database, sql.as_ptr(), out)
        })?;
        success("query MSI property", unsafe { (self.execute)(view.id, 0) })?;
        let record = self.handle(key, |out| unsafe { (self.fetch)(view.id, out) })?;
        let mut buffer = [0u16; 512];
        let mut count = buffer.len() as u32;
        let rc = unsafe { (self.text)(record.id, 1, buffer.as_mut_ptr(), &mut count) };
        read_text(key, rc, &buffer, count)
    }

    fn template(&self, database: u32) -> Result<String, String> {
        let summary = self.handle("open MSI summary", |out| unsafe {
            (self.summary)(database, null(), 0, out)
        })?;
        let mut buffer = [0u16; 512];
        let mut count = buffer.len() as u32;
        let mut kind = 0;
        let rc = unsafe {
            (self.summary_property)(
                summary.id,
                7, /* PID_TEMPLATE */
                &mut kind,
                null_mut(),
                null_mut(),
                buffer.as_mut_ptr(),
                &mut count,
            )
        };
        let value = read_text("MSI architecture", rc, &buffer, count)?;
        if kind != 30 {
            // VT_LPSTR in the Summary Information stream
            return Err("Missing MSI platform template".into());
        }
        Ok(value)
    }
}

// Every caller supplies the matching msiquery.h ABI and keeps the library loaded.
unsafe fn symbol<T: Copy>(dll: &Library, name: &[u8]) -> Result<T, String> {
    unsafe { dll.get::<T>(name) }
        .map(|s| *s)
        .map_err(|e| format!("Windows Installer API: {e}"))
}

struct Handle<'a> {
    id: u32,
    api: &'a Msi,
}
impl Drop for Handle<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.close)(self.id) };
    }
}

fn success(op: &str, rc: u32) -> Result<(), String> {
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("{op} failed (Windows Installer {rc})"))
    }
}

fn read_text(op: &str, rc: u32, buf: &[u16], len: u32) -> Result<String, String> {
    success(op, rc)?;
    let value = buf
        .get(..len as usize)
        .ok_or("Invalid MSI property length")?;
    String::from_utf16(value).map_err(|_| format!("Invalid UTF-16 in {op}"))
}

fn numeric_core(version: &str) -> Result<&str, String> {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<_> = core.split('.').collect();
    let valid = parts.len() == 3
        && parts.iter().zip([255, 255, 65535]).all(|(part, limit)| {
            !part.is_empty()
                && (part.len() == 1 || !part.starts_with('0'))
                && part.bytes().all(|b| b.is_ascii_digit())
                && part.parse::<u32>().is_ok_and(|n| n <= limit)
        });
    if valid {
        Ok(core)
    } else {
        Err("Release version cannot be represented by MSI".into())
    }
}

fn validate_package(path: &Path, version: &str) -> Result<(), String> {
    let core = numeric_core(version)?;
    let api = Msi::load()?;
    let path = wide(path.as_os_str())?;
    let db = api.handle("open MSI read-only", |out| unsafe {
        (api.open)(path.as_ptr(), null(), out)
    })?;
    for (key, expected) in [
        ("Manufacturer", "RiverSwarm"),
        ("ProductName", "RiverSwarm"),
        ("ProductVersion", core),
        ("RIVERSWARM_RELEASE_VERSION", version),
    ] {
        if api.read_property(db.id, key)? != expected {
            return Err(format!(
                "MSI {key} does not match the selected RiverSwarm release"
            ));
        }
    }
    if !api
        .read_property(db.id, "UpgradeCode")?
        .eq_ignore_ascii_case(FAMILY)
    {
        return Err("MSI belongs to a different upgrade family".into());
    }
    if api.template(db.id)?.split(';').next() != Some("x64") {
        return Err("MSI requires a different processor architecture".into());
    }
    Ok(())
}

fn installer_command(path: &Path) -> Result<Command, String> {
    if !path.is_absolute() {
        return Err("MSI path must be absolute".into());
    }
    let mut directory = vec![0u16; 32768];
    let len =
        unsafe { GetSystemDirectoryW(directory.as_mut_ptr(), directory.len() as u32) } as usize;
    if len == 0 || len >= directory.len() {
        return Err("Cannot locate the Windows system directory".into());
    }
    let directory = PathBuf::from(OsString::from_wide(&directory[..len]));
    let mut cmd = Command::new(directory.join("msiexec.exe"));
    cmd.current_dir(directory)
        .arg("/i")
        .arg(path)
        .args(["/qn", "/norestart"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    Ok(cmd)
}

fn install_result(code: Option<i32>) -> Result<(), String> {
    match code {
        Some(0 | 3010) => Ok(()),
        _ => Err(format!(
            "Windows Installer did not complete successfully ({code:?})"
        )),
    }
}

pub(super) fn install(path: &Path, version: &str) -> Result<(), String> {
    let mut command = installer_command(path)?;
    // Keep the verified bytes locked against writes, replacement and deletion through installer exit.
    let _held = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| format!("Cannot lock the update package: {e}"))?;
    validate_package(path, version)?;
    let status = command
        .status()
        .map_err(|e| format!("Cannot run Windows Installer: {e}"))?;
    install_result(status.code())
}

#[cfg(test)]
#[path = "msi_tests.rs"]
mod tests;
