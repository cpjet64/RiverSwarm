#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
#[path = "../setup/mod.rs"]
mod setup;

#[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
fn main() {
    // Preserve Windows setup exit codes beyond the u8 range of ExitCode.
    std::process::exit(setup::run());
}

#[cfg(not(all(windows, target_arch = "x86_64", feature = "windows-desktop")))]
fn main() {
    eprintln!("RiverSwarm Setup requires Windows x64.");
    std::process::exit(1);
}
