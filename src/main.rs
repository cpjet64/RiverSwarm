use std::{env, io::Write, process::ExitCode};

mod vm_cli;

#[cfg(target_os = "macos")]
mod macos_guard;

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [] => help(),
        [arg] if arg == "--help" || arg == "-h" => help(),
        [arg, rest @ ..] if arg == "vm" => vm_cli::dispatch(rest)?,
        #[cfg(target_os = "macos")]
        [arg, rest @ ..] if arg == "--qemu-guardian" => macos_guard::run(rest)?,
        [arg] if arg == "--version" || arg == "-V" => {
            println!("RiverSwarm {}", env!("CARGO_PKG_VERSION"));
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        [arg] if arg == "probe" => windows::probe()?,
        #[cfg(all(windows, target_arch = "x86_64"))]
        [arg] if arg == "--whp-worker" => windows::execute()?,
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        [arg] if arg == "probe" => {
            return Err("The execution probe currently requires a Windows x64 host.".into());
        }
        _ => return Err("Unknown arguments. Run riverswarm --help for usage.".into()),
    }
    Ok(())
}

fn help() {
    println!(
        "RiverSwarm {}\n\nUsage: riverswarm <command>\n\n  vm --help   Create and run isolated development VMs\n  probe       Run a disposable Windows x64 hypervisor diagnostic\n  --version   Show the RiverSwarm version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> ExitCode {
    let Ok(args) = env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        let _ = writeln!(std::io::stderr(), "Command arguments must be Unicode.");
        return ExitCode::FAILURE;
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}
