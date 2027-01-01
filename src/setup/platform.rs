use super::{Action, Failure, Result};
use riverswarm::update_trust::VerifiedAsset;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{LibraryLoader::*, SystemInformation::GetSystemDirectoryW, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::w,
};

pub(super) fn system_directory() -> Result<PathBuf> {
    let mut text = vec![0u16; 32768];
    let size = unsafe { GetSystemDirectoryW(text.as_mut_ptr(), text.len() as u32) } as usize;
    if size == 0 || size >= text.len() {
        return Err("Cannot identify the Windows system directory.".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&text[..size])))
}

pub(super) fn initialize() -> Result<()> {
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err("Cannot limit setup libraries to Windows system components.".into());
    }
    std::env::set_current_dir(system_directory()?)?;
    Ok(())
}

pub(super) fn elevated() -> Result<bool> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            ptr::from_mut(&mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };
    let error = io::Error::last_os_error();
    unsafe { CloseHandle(token) };
    if ok == 0 || size != size_of::<TOKEN_ELEVATION>() as u32 {
        return Err(error.into());
    }
    Ok(elevation.TokenIsElevated != 0)
}

pub(super) fn elevate(image: &Path, action: &Action, verified: VerifiedAsset) -> Result<()> {
    let path: Vec<_> = image.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<_> = action.elevated_args().encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: path.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Err(Failure::cancelled());
        }
        return Err(error.into());
    }
    // The child re-verifies its own image and scope before accessing either root.
    // Release the file guard here so Settings can uninstall its own cached setup.
    drop(verified);
    if info.hProcess.is_null() {
        return Err("The administrator process did not start.".into());
    }
    let mut code = 0;
    let ok = unsafe {
        WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code) != 0
    };
    unsafe { CloseHandle(info.hProcess) };
    if !ok {
        return Err("Cannot determine whether setup completed. Check Installed apps.".into());
    }
    if code == 0 {
        Ok(())
    } else {
        Err(Failure::child(code as i32))
    }
}

pub(super) fn embedded() -> Result<&'static [u8]> {
    // This immutable RCDATA belongs to the process's own mapped image. Windows
    // retains the resource for the lifetime of the executable module.
    let module = unsafe { GetModuleHandleW(ptr::null()) };
    let resource = unsafe { FindResourceW(module, 101usize as _, 10usize as _) };
    if resource.is_null() {
        return Err("The setup payload is missing. Download the complete setup executable.".into());
    }
    let size = unsafe { SizeofResource(module, resource) } as usize;
    let handle = unsafe { LoadResource(module, resource) };
    if handle.is_null() || !(1..=1024 * 1024 * 1024).contains(&size) {
        return Err("Invalid setup payload size.".into());
    }
    let data = unsafe { LockResource(handle) }.cast::<u8>();
    if data.is_null() {
        return Err("Cannot read the embedded setup payload.".into());
    }
    Ok(unsafe { std::slice::from_raw_parts(data, size) })
}
