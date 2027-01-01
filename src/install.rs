//! The installer, desktop and update helper agree on two independent Windows products.
//! A signed installed inventory alone never grants permission to write an arbitrary path.

use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::{Com::CoTaskMemFree, Registry::*},
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_LocalAppData, FOLDERID_ProgramFilesX64,
            FOLDERID_Programs, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

fn folder(id: &GUID) -> Result<PathBuf, String> {
    let mut text = ptr::null_mut();
    // Windows returns a task-allocated, NUL-terminated string, including on paths
    // where the final subdirectory has not been created yet.
    let hr =
        unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, ptr::null_mut(), &mut text) };
    if hr < 0 || text.is_null() {
        unsafe { CoTaskMemFree(text.cast()) };
        return Err(format!(
            "Cannot locate a Windows installation folder ({hr:#x})."
        ));
    }
    let mut length = 0;
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
    }
    let path = OsString::from_wide(unsafe { std::slice::from_raw_parts(text, length) });
    unsafe { CoTaskMemFree(text.cast()) };
    Ok(PathBuf::from(path))
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
        }
    }

    pub fn directory(self) -> Result<PathBuf, String> {
        let base = match self {
            Self::User => folder(&FOLDERID_LocalAppData)?.join("Programs"),
            Self::System => folder(&FOLDERID_ProgramFilesX64)?,
        };
        Ok(base.join("RiverSwarm"))
    }

    pub fn shortcut(self) -> Result<PathBuf, String> {
        match self {
            Self::User => Ok(folder(&FOLDERID_Programs)?.join("RiverSwarm.lnk")),
            Self::System => {
                Ok(folder(&FOLDERID_CommonPrograms)?.join("RiverSwarm (All Users).lnk"))
            }
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::User => "RiverSwarm (Current User)",
            Self::System => "RiverSwarm (All Users)",
        }
    }

    pub fn hive(self) -> HKEY {
        match self {
            Self::User => HKEY_CURRENT_USER,
            Self::System => HKEY_LOCAL_MACHINE,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::User => r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RiverSwarm.User",
            Self::System => {
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RiverSwarm.System"
            }
        }
    }

    pub fn at(root: &Path) -> Result<Option<Self>, String> {
        for scope in [Self::System, Self::User] {
            let fixed = scope.directory()?;
            if root == fixed
                || matches!((root.canonicalize(), fixed.canonicalize()), (Ok(a), Ok(b)) if a == b)
            {
                return Ok(Some(scope));
            }
        }
        Ok(None)
    }

    /// Only a directory outside *both* reserved locations can be a portable copy.
    pub fn registered(root: &Path, version: &str) -> Result<Option<Self>, String> {
        let Some(scope) = Self::at(root)? else {
            return Ok(None);
        };
        let current = scope
            .version()?
            .ok_or("This copy needs to be repaired with RiverSwarm Setup.")?;
        if current != version {
            return Err(
                "The installed files and Windows registration disagree. Run Setup again.".into(),
            );
        }
        Ok(Some(scope))
    }

    pub fn version(self) -> Result<Option<String>, String> {
        let mut handle = ptr::null_mut();
        let key = wide(self.key());
        let rc = unsafe {
            RegOpenKeyExW(
                self.hive(),
                key.as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_WOW64_64KEY,
                &mut handle,
            )
        };
        match rc {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            ERROR_SUCCESS => {}
            _ => return Err(format!("Cannot read RiverSwarm registration ({rc}).")),
        }
        let key = Registration(handle);
        let version = key.read("DisplayVersion")?;
        if key.read("DisplayName")? != self.display_name()
            || key.read("RiverSwarmScope")? != self.as_str()
            || Path::new(&key.read("InstallLocation")?) != self.directory()?
            || version.len() > 128
            || semver::Version::parse(&version).is_err()
        {
            return Err("Unexpected Windows registration for RiverSwarm.".into());
        }
        Ok(Some(version))
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

struct Registration(HKEY);
impl Drop for Registration {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Registration {
    fn read(&self, name: &str) -> Result<String, String> {
        let mut data = vec![0u16; 32768];
        let mut bytes = (data.len() * 2) as u32;
        let value = wide(name);
        let status = unsafe {
            RegGetValueW(
                self.0,
                ptr::null(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS || bytes < 4 || !bytes.is_multiple_of(2) {
            return Err(format!("Cannot validate installed {name} ({status})."));
        }
        data.truncate(bytes as usize / 2);
        if data.pop() != Some(0) || data.contains(&0) {
            return Err(format!("Invalid installed {name}."));
        }
        String::from_utf16(&data).map_err(|_| format!("Invalid Unicode in {name}."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_installation_uses_its_own_known_folders_and_hive() {
        for scope in [Scope::User, Scope::System] {
            let root = scope.directory().unwrap();
            assert_eq!(Scope::at(&root), Ok(Some(scope)));
            assert_eq!(Scope::at(&root.join("custom")), Ok(None));
            assert_eq!(root.file_name().unwrap(), "RiverSwarm");
            assert!(root.is_absolute());
            assert!(scope.shortcut().unwrap().is_absolute());
        }
        assert_ne!(Scope::User.hive(), Scope::System.hive());
        assert_ne!(Scope::User.key(), Scope::System.key());
        assert_ne!(Scope::User.shortcut(), Scope::System.shortcut());
        assert_ne!(Scope::User.directory(), Scope::System.directory());
        let app = std::env::current_exe().unwrap();
        assert_eq!(Scope::registered(app.parent().unwrap(), "0.1.0"), Ok(None));
    }
}
