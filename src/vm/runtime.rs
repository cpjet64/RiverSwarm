//! The lifecycle belongs to the library. A host engine owns exactly one
//! guest and must synchronously reap its process before releasing the lease.
use super::{Library, RunOptions, Vm, qemu};
use std::{
    fs::File,
    path::Path,
    sync::mpsc::{Receiver, SyncSender},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct ConsoleIo {
    pub input: Receiver<Vec<u8>>,
    pub output: SyncSender<Vec<u8>>,
    pub diagnostics: SyncSender<String>,
}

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
    /// Send the resume request to the paused engine without waiting for a reply.
    fn resume(&mut self) -> Result<(), String>;
    /// Report a shutdown only after a clean guest stop and successful engine exit.
    fn poll(&mut self, delay: Duration) -> Result<GuestEvent, String>;
    fn shutdown(&mut self, force: bool) -> Result<(), String>;
    fn report(&self, message: String);
}

pub(super) enum GuestEvent {
    Starting,
    Running,
    Shutdown(&'static str),
    ShutdownRejected(String),
}

fn supervise(lib: &Library, id: &str, mut guest: impl Guest) -> Result<(), String> {
    if !lib.resume_unless_stopped(id, || guest.resume())? {
        // The engine is paused before its first instruction. Cancel the
        // launch without booting a guest merely to ask it to power down.
        return guest.shutdown(true);
    }
    let mut running = false;
    let mut next = Instant::now();
    let mut sent = false;
    let mut announced = false;
    let mut rejected = None;
    let mut warned = false;
    loop {
        if Instant::now() >= next {
            // A busy metadata store cannot be allowed to cut power to a VM.
            // Retain the process and its lease while retrying status changes.
            if running && !announced {
                announced = lib.running(id).is_ok();
            }
            if let Some(reason) = rejected.as_deref()
                && lib.reject_shutdown(id, reason).is_ok()
            {
                rejected = None;
                sent = false;
            }
            match lib.request(id) {
                Ok(2) => return guest.shutdown(true),
                Ok(1) if running && !sent => {
                    sent = true;
                    rejected = guest.shutdown(false).err();
                }
                Err(e) if !warned => {
                    warned = true;
                    guest.report(format!("VM control unavailable. Retrying. {e}"));
                }
                Ok(_) => warned = false,
                Err(_) => {}
            }
            next = Instant::now() + Duration::from_millis(150);
        }
        match guest.poll(Duration::from_millis(12))? {
            GuestEvent::Running if !running => {
                running = true;
                next = Instant::now();
            }
            GuestEvent::Starting | GuestEvent::Running => {}
            GuestEvent::Shutdown(_) => return Ok(()),
            GuestEvent::ShutdownRejected(reason) => rejected = Some(reason),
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
    output: SyncSender<Vec<u8>>,
    diagnostics: SyncSender<String>,
) -> Result<(), String> {
    run_on(
        lib,
        id,
        options,
        qemu::Qemu {
            input: Some(ConsoleIo {
                input,
                output,
                diagnostics,
            }),
        },
    )
}
