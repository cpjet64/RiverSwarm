mod arguments;
mod monitor;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod platform;
mod process;
mod serial;

use super::runtime::{Backend, ConsoleIo, Guest, GuestEvent, Launch};
use monitor::Monitor;
use process::Process;
use serial::Console;
use std::{env, time::Duration};

pub(super) struct Qemu {
    pub input: Option<ConsoleIo>,
}

pub(super) struct Session {
    process: Process,
    qmp: Monitor,
    console: Option<Console>,
}

impl Backend for Qemu {
    type Session = Session;

    fn launch(self, spec: Launch<'_>) -> Result<Session, String> {
        let accel = arguments::accelerator(spec.vm.accel, env::consts::OS, env::consts::ARCH)?;
        let exe = arguments::executable()?;
        let mut cmd = arguments::command(&exe, spec.vm, spec.disk, spec.options, accel)?;
        let port = if self.input.is_some() {
            Some(platform::Port::configure(&mut cmd, spec.disk)?)
        } else {
            cmd.args(["-serial", "none"]);
            None
        };
        let mut process = Process::spawn(&mut cmd, &spec)
            .map_err(|e| format!("Cannot start QEMU with {accel}: {e}"))?;
        let (qmp, console) = process
            .initialize(port, self.input)
            .map_err(|e| process.failure(format!("QEMU ({accel}): {e}")))?;
        if let Some(port) = &console {
            port.report(format!("RiverSwarm: accelerator={accel}"));
        }
        Ok(Session {
            process,
            qmp,
            console,
        })
    }
}

impl Session {
    fn quit(&mut self) -> Result<(), String> {
        self.qmp
            .power_off()
            .and_then(|_| self.process.wait())
            .map_err(|e| self.process.failure(e))
    }
}

impl Guest for Session {
    fn resume(&mut self) -> Result<(), String> {
        self.qmp.resume()
    }

    fn report(&self, message: String) {
        if let Some(console) = &self.console {
            console.report(message);
        }
    }

    fn poll(&mut self, delay: Duration) -> Result<GuestEvent, String> {
        if let Some(console) = &mut self.console
            && let Err(e) = console.pump()
        {
            console.report(format!("Guest console disconnected: {e}"));
            self.console = None;
        }
        #[cfg(unix)]
        let delay = self
            .console
            .as_ref()
            .map_or(delay, |port| port.wait_for_data(delay));
        let event = self.qmp.poll(delay).map_err(|e| self.process.failure(e))?;
        let GuestEvent::Shutdown(reason) = event else {
            return Ok(event);
        };
        self.report(format!("RiverSwarm: shutdown={reason}"));
        if let Some(console) = &mut self.console {
            console
                .output()
                .map_err(|e| format!("Final serial read: {e}"))?;
        }
        self.quit()?;
        Ok(event)
    }

    fn shutdown(&mut self, force: bool) -> Result<(), String> {
        if force {
            self.quit()
        } else {
            self.qmp.request_shutdown()
        }
    }
}
