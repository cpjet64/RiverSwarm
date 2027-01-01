use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr};
use windows_sys::Win32::System::Registry::*;

#[path = "startup_observer.rs"]
mod observer;

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn wide(v: &OsStr) -> Vec<u16> {
    v.encode_wide().chain([0]).collect()
}

fn subkey(parent: HKEY, name: &str) -> Key {
    let mut key = ptr::null_mut();
    let result = unsafe {
        RegCreateKeyExW(
            parent,
            wide(name.as_ref()).as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        )
    };
    assert_eq!(result, 0, "create private registry fixture");
    Key(key)
}

struct Override;
impl Drop for Override {
    fn drop(&mut self) {
        unsafe {
            RegOverridePredefKey(HKEY_CURRENT_USER, ptr::null_mut());
        }
    }
}

#[test]
fn maintenance_marker_allows_the_desktop_to_exit_without_interaction() {
    let exe = std::env::current_exe().unwrap();
    // Only the dedicated copied test process substitutes its private HKCU mapping.
    if exe.file_name() != Some(OsStr::new("riverswarm-private-hive-test.exe")) {
        observer::run("--hive-test", &exe);
        return;
    }
    let root = exe.parent().unwrap();
    let hive_file = wide(root.join("fixture.dat").as_os_str());
    let mut key = ptr::null_mut();
    let rc = unsafe {
        RegLoadAppKeyW(
            hive_file.as_ptr(),
            &mut key,
            KEY_ALL_ACCESS,
            REG_PROCESS_APPKEY,
            0,
        )
    };
    assert_eq!(rc, 0, "create a file-backed private registry hive");
    let hive = Key(key);
    let private_hkcu = subkey(hive.0, "TestUser");
    let marker = subkey(private_hkcu.0, r"Software\RiverSwarm\Installer\Maintenance");
    let path = wide(root.as_os_str());
    let rc = unsafe {
        RegSetValueExW(
            marker.0,
            wide("Directory".as_ref()).as_ptr(),
            0,
            REG_SZ,
            path.as_ptr().cast(),
            (path.len() * 2) as u32,
        )
    };
    assert_eq!(rc, 0);
    let rc = unsafe { RegOverridePredefKey(HKEY_CURRENT_USER, private_hkcu.0) };
    assert_eq!(rc, 0);
    let _mapping = Override;
    assert_eq!(crate::main(), std::process::ExitCode::SUCCESS);
    std::fs::write(root.join("maintenance-observed"), b"exited").unwrap();
}
