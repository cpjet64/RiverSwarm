//! Windows setup always derives the destination from a scope, never from command
//! line paths, environment overrides, download metadata or an uninstall record.
mod arguments;
mod dialog;
mod files;
mod maintenance;
mod platform;
mod registration;
mod retire;
mod shortcut;
mod transaction;

use arguments::{Action, Request};
use riverswarm::{install::Scope, update_trust::verify_setup};
use std::{env, io};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CACHE: &str = "riverswarm-setup.exe";
const SESSION: &str = ".riverswarm-session.lock";
const WORK: &str = ".riverswarm-setup";
const INTENT: &str = "intent.json";
const COMPLETE: &str = "complete.json";
const LINK: &str = "start.lnk";
const OWNED: [&str; 7] = [
    "riverswarm.exe",
    "updater/riverswarm-update.exe",
    "riverswarm-package.json",
    "riverswarm-package.cat",
    "riverswarm-desktop.exe",
    CACHE,
    LINK,
];
type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug)]
struct Failure {
    code: i32,
    message: String,
}

impl Failure {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn cancelled() -> Self {
        Self::new(1223, "Setup canceled.")
    }

    fn child(code: i32) -> Self {
        let message = match code {
            1618 => "Close RiverSwarm for all users and try again.",
            1638 => {
                "Setup and the selected installation have different versions. Check for updates again."
            }
            5104 => {
                "The Start menu shortcut could not be changed. Setup restored the previous installation."
            }
            5105 => "Setup could not finish recovery. Close all copies and rerun the signed setup.",
            _ => {
                "Windows could not finish setup for all users. Close all copies of RiverSwarm and try again."
            }
        };
        Self::new(code, message)
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::new(1603, message)
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self::new(1603, message)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::new(1603, error.to_string())
    }
}

fn perform(request: &Request) -> Result<()> {
    platform::initialize()?;
    let scope = match request.scope {
        Some(scope) => scope,
        None => dialog::choose()?,
    };
    if !request.quiet {
        dialog::confirm(scope, &request.action)?;
    }
    let image = env::current_exe()?;
    let signature = verify_setup(&image)?;
    match (scope, platform::elevated()?) {
        (Scope::System, false) if request.elevated => {
            Err("Windows did not grant administrator approval.".into())
        }
        (Scope::System, false) => platform::elevate(&image, &request.action, signature),
        (Scope::User, true) => Err("For a personal installation, open Setup normally from your own account without Run as administrator.".into()),
        _ => maintenance::execute(scope, &request.action, &image, signature),
    }
}

pub(super) fn run() -> i32 {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let quiet = args.iter().any(|arg| arg == "--quiet");
    let request = match Request::parse(args.into_iter()) {
        Ok(value) => value,
        Err(e) => {
            if !quiet {
                dialog::error(&e);
            }
            return e.code;
        }
    };
    let result = perform(&request);
    if request.quiet {
        if let Err(ref error) = result {
            eprintln!("{}", error.message);
        }
    } else {
        dialog::report(&result, &request.action);
    }
    result.err().map_or(0, |e| e.code)
}
