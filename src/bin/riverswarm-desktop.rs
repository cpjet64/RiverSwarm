#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "../desktop/mod.rs"]
mod desktop;

#[cfg(all(windows, target_arch = "x86_64"))]
fn main() -> std::process::ExitCode {
    match desktop::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            desktop::show_error(&error);
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() -> std::process::ExitCode {
    eprintln!("The RiverSwarm desktop requires Windows x64.");
    std::process::ExitCode::FAILURE
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
#[path = "../../tests/desktop_windows/startup.rs"]
mod startup_tests;
