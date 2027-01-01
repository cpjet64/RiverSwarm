use std::{env, process::ExitCode};

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [] => help(),
        [arg] if arg == "--help" || arg == "-h" => help(),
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
        "RiverSwarm {}\n\nUsage: riverswarm <command>\n\n  probe       Run a disposable Windows x64 hypervisor diagnostic\n  --version   Show the RiverSwarm version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> ExitCode {
    let args = env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
