use super::{Action, Failure, Result};
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use riverswarm::install::Scope;
use std::ptr;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::{Controls::*, WindowsAndMessaging::*},
    },
    core::w,
};

const USER: i32 = 101;
const SYSTEM: i32 = 102;
const INSTALL: i32 = 1000;

fn title() -> Vec<u16> {
    concat!("RiverSwarm ", env!("CARGO_PKG_VERSION"), " Setup")
        .encode_utf16()
        .chain([0])
        .collect()
}

unsafe extern "system" fn update_shield(
    hwnd: HWND,
    message: u32,
    choice: WPARAM,
    _: LPARAM,
    _: isize,
) -> i32 {
    if message == TDN_RADIO_BUTTON_CLICKED as u32 {
        unsafe {
            SendMessageW(
                hwnd,
                TDM_SET_BUTTON_ELEVATION_REQUIRED_STATE as u32,
                INSTALL as usize,
                (choice == SYSTEM as usize) as isize,
            );
        }
    }
    0
}

pub(super) fn choose() -> Result<Scope> {
    let title = title();
    let install = TASKDIALOG_BUTTON {
        nButtonID: INSTALL,
        pszButtonText: w!("Install"),
    };
    let radios = [
        TASKDIALOG_BUTTON {
            nButtonID: USER,
            pszButtonText: w!("Just for me"),
        },
        TASKDIALOG_BUTTON {
            nButtonID: SYSTEM,
            pszButtonText: w!("All users"),
        },
    ];
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: title.as_ptr(),
        pszMainInstruction: w!("Who can use RiverSwarm on this PC?"),
        pszContent: w!(
            "Choose Just for me to install in your profile without administrator rights. All users installs in Program Files and requires administrator approval."
        ),
        cButtons: 1,
        pButtons: &install,
        nDefaultButton: INSTALL,
        cRadioButtons: radios.len() as u32,
        pRadioButtons: radios.as_ptr(),
        nDefaultRadioButton: USER,
        pfCallback: Some(update_shield),
        Anonymous2: TASKDIALOGCONFIG_1 {
            pszFooterIcon: TD_WARNING_ICON,
        },
        pszFooter: w!(
            "Development preview for disposable tests only. Do not use with live VMs or valuable data."
        ),
        cxWidth: 285,
        ..Default::default()
    };
    show(&config)
}

fn show(config: &TASKDIALOGCONFIG) -> Result<Scope> {
    // The packaged executable activates Common Controls v6 through its manifest.
    // Resolve the export here so an unbundled development build fails gracefully.
    type Dialog =
        unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut i32) -> i32;
    let library = unsafe { Library::load_with_flags("comctl32.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|e| e.to_string())?;
    let show = unsafe { library.get::<Dialog>(b"TaskDialogIndirect\0") }
        .map_err(|_| "Open the packaged RiverSwarm Setup for Windows x64.")?;
    let mut button = 0;
    let mut choice = 0;
    if unsafe { show(config, &mut button, &mut choice, ptr::null_mut()) } < 0 {
        return Err("Windows could not display RiverSwarm Setup.".into());
    }
    match (button, choice) {
        (INSTALL, USER) => Ok(Scope::User),
        (INSTALL, SYSTEM) => Ok(Scope::System),
        _ => Err(Failure::cancelled()),
    }
}

pub(super) fn confirm(scope: Scope, action: &Action) -> Result<()> {
    let question = match action {
        Action::Uninstall => format!(
            "Remove {}?\n\nYour settings, local resources and VM data will be kept.",
            scope.display_name()
        ),
        Action::Repair => format!(
            "Repair {} using the signed files in this setup?",
            scope.display_name()
        ),
        Action::Install | Action::Update { .. } => return Ok(()),
    };
    if message(&question, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES {
        Ok(())
    } else {
        Err(Failure::cancelled())
    }
}

pub(super) fn report(outcome: &Result<()>, action: &Action) {
    match outcome {
        Ok(_) if action == &Action::Uninstall => {}
        Ok(_) => {
            message(action.success(), MB_ICONINFORMATION);
        }
        Err(e) if e.code != 1223 => error(e),
        _ => {}
    }
}

pub(super) fn error(error: &Failure) {
    message(
        &format!("{}\n\nSetup error {}", error.message, error.code),
        MB_ICONERROR,
    );
}

fn message(text: &str, style: u32) -> i32 {
    let text: Vec<_> = text.encode_utf16().chain([0]).collect();
    unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), title().as_ptr(), style) }
}
