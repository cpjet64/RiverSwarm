//! The lifecycle belongs to the library. A host engine owns exactly one
//! guest and must synchronously reap its process before releasing the lease.
use super::{Library, RunOptions, Vm, qemu};
use std::{
    fs::File,
    path::Path,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

pub(super) struct Launch<'a> {
    pub vm: &'a Vm,
    pub disk: &'a Path,
    pub lease: &'a File,
    pub options: &'a RunOptions,
}

pub(super) trait Backend {
    type Session: Guest;
    fn launch(self, spec: Launch<'_>) -> Result<Self::Session, String>;
}

pub(super) trait Guest {
    /// Report true only after a clean guest shutdown and successful engine exit.
    fn exited(&mut self, delay: Duration) -> Result<bool, String>;
    fn shutdown(&mut self, force: bool) -> Result<(), String>;
}

fn supervise(lib: &Library, id: &str, mut guest: impl Guest) -> Result<(), String> {
    lib.running(id)?;
    let mut next = Instant::now();
    let mut sent = false;
    loop {
        if Instant::now() >= next {
            match lib.request(id)? {
                2 => return guest.shutdown(true),
                1 if !sent => {
                    guest.shutdown(false)?;
                    sent = true;
                }
                _ => {}
            }
            next = Instant::now() + Duration::from_millis(150);
        }
        if guest.exited(Duration::from_millis(12))? {
            return Ok(());
        }
    }
}

fn run_on(
    lib: &Library,
    id: &str,
    options: RunOptions,
    backend: impl Backend,
) -> Result<(), String> {
    let (vm, disk, lease) = lib.start(id)?;
    let result = backend
        .launch(Launch {
            vm: &vm,
            disk: &disk,
            lease: &lease,
            options: &options,
        })
        .and_then(|session| supervise(lib, id, session));
    let finish = lib.finish(id, result.as_ref().err().map(String::as_str));
    drop(lease);
    match (result, finish) {
        (Err(guest), Err(db)) => Err(format!("{guest} {db}")),
        (result, finish) => result.and(finish),
    }
}

/// Run a managed VM until shutdown. Open an independent library connection
/// in another thread or process to observe it or request a stop.
pub fn run(lib: &mut Library, id: &str, options: RunOptions) -> Result<(), String> {
    run_on(lib, id, options, qemu::Qemu { input: None })
}

/// Run with a raw serial console. The foreground CLI owns stdin and stdout.
/// Monitor traffic travels on a separate private channel.
pub fn run_console(
    lib: &mut Library,
    id: &str,
    options: RunOptions,
    input: Receiver<Vec<u8>>,
) -> Result<(), String> {
    run_on(lib, id, options, qemu::Qemu { input: Some(input) })
}
