use riverswarm::install::Scope;
use std::{path::Path, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::*,
};

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn values(scope: Scope, version: &str, root: &Path) -> Result<Vec<(&'static str, String)>, String> {
    if version.len() > 128 || semver::Version::parse(version).is_err() {
        return Err("Invalid RiverSwarm registration version.".into());
    }
    let root = root
        .to_str()
        .ok_or("The installation directory is not valid Unicode.")?;
    let launcher = format!(
        r#""{root}\riverswarm-setup.exe" --scope {}"#,
        scope.as_str()
    );
    let uninstall = format!("{launcher} --uninstall");
    Ok(vec![
        ("DisplayName", scope.display_name().into()),
        ("DisplayVersion", version.into()),
        ("Publisher", "Curt P. Software".into()),
        ("InstallLocation", root.into()),
        ("RiverSwarmScope", scope.as_str().into()),
        (
            "DisplayIcon",
            format!(r#""{root}\riverswarm-desktop.exe",0"#),
        ),
        ("QuietUninstallString", format!("{uninstall} --quiet")),
        ("UninstallString", uninstall),
        ("ModifyPath", format!("{launcher} --repair")),
    ])
}

fn check(status: u32, operation: &str) -> Result<(), String> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!(
            "Cannot {operation} in the Windows uninstall registry ({status})."
        ))
    }
}

pub(super) fn write(scope: Scope, version: Option<&str>) -> Result<(), String> {
    let name = wide(scope.key());
    let Some(version) = version else {
        // Nonrecursive deletion refuses to remove a leaf containing other subkeys.
        let status = unsafe { RegDeleteKeyExW(scope.hive(), name.as_ptr(), KEY_WOW64_64KEY, 0) };
        return match status {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            _ => check(status, "delete the RiverSwarm entry"),
        };
    };
    let values = values(scope, version, &scope.directory()?)?;
    let mut key = ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            scope.hive(),
            name.as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        )
    };
    check(status, "open the RiverSwarm entry")?;
    let key = Key(key);
    for (name, value) in values {
        let value = wide(&value);
        let length = u32::try_from(std::mem::size_of_val(value.as_slice()))
            .map_err(|_| "Registry value is too long.")?;
        let status = unsafe {
            RegSetValueExW(
                key.0,
                wide(name).as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                length,
            )
        };
        check(status, &format!("write {name}"))?;
    }
    let zero = 0u32.to_le_bytes();
    let status = unsafe {
        RegSetValueExW(
            key.0,
            wide("NoModify").as_ptr(),
            0,
            REG_DWORD,
            zero.as_ptr(),
            4,
        )
    };
    check(status, "enable Repair through Change")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn arp_writes_the_matching_identity_and_quoted_maintenance_commands() {
        let root = Path::new(r"C:\Example Folder\RiverSwarm");
        for scope in [Scope::User, Scope::System] {
            let vals: BTreeMap<_, _> = values(scope, "1.2.3-beta.1+test", root)
                .unwrap()
                .into_iter()
                .collect();
            assert_eq!(vals["DisplayName"], scope.display_name());
            assert_eq!(vals["RiverSwarmScope"], scope.as_str());
            assert_eq!(vals["InstallLocation"], root.to_str().unwrap());
            assert_eq!(vals["DisplayVersion"], "1.2.3-beta.1+test");
            assert_eq!(vals["Publisher"], "Curt P. Software");
            assert_eq!(
                vals["DisplayIcon"],
                r#""C:\Example Folder\RiverSwarm\riverswarm-desktop.exe",0"#
            );
            let prefix = format!(
                r#""C:\Example Folder\RiverSwarm\riverswarm-setup.exe" --scope {}"#,
                scope.as_str()
            );
            assert_eq!(vals["UninstallString"], format!("{prefix} --uninstall"));
            assert_eq!(
                vals["QuietUninstallString"],
                format!("{prefix} --uninstall --quiet")
            );
            assert_eq!(vals["ModifyPath"], format!("{prefix} --repair"));
        }
        assert!(values(Scope::User, "1.2", root).is_err());
        assert!(values(Scope::System, "bad\0version", root).is_err());
    }
}
