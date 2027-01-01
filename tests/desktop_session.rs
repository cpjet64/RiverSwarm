#![cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]

#[path = "desktop_windows/startup_observer.rs"]
mod observer;

#[test]
fn busy_and_actionable_startup_reach_the_expected_public_outcomes() {
    observer::run(
        "--application",
        std::path::Path::new(env!("CARGO_BIN_EXE_riverswarm-desktop")),
    );
}
