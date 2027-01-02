pub mod vm;

#[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
#[path = "desktop/trust/mod.rs"]
pub mod update_trust;

#[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
pub mod install;

#[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
pub mod package;
