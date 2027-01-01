#[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
#[path = "../update/mod.rs"]
mod update;

fn main() -> std::process::ExitCode {
    #[cfg(all(windows, target_arch = "x86_64", feature = "windows-desktop"))]
    {
        match update::run(std::env::args_os().skip(1)) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                std::process::ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(all(windows, target_arch = "x86_64", feature = "windows-desktop")))]
    std::process::ExitCode::FAILURE
}
