use super::platform::{Stream, pending};
use crate::vm::runtime::ConsoleIo;
use std::io::{self, Read, Write};

pub(super) struct Console {
    stream: Stream,
    io: ConsoleIo,
    pending: Vec<u8>,
    lost_output: bool,
}

impl Console {
    pub fn new(stream: Stream, io: ConsoleIo) -> Self {
        Self {
            stream,
            io,
            pending: Vec::new(),
            lost_output: false,
        }
    }

    pub fn pump(&mut self) -> io::Result<()> {
        self.output()?;
        if self.pending.is_empty() {
            let Ok(bytes) = self.io.input.try_recv() else {
                return Ok(());
            };
            self.pending = bytes;
        }
        match self.stream.write(&self.pending) {
            Ok(n) => {
                self.pending.drain(..n);
            }
            Err(e) if pending(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub fn report(&self, message: String) {
        // A reader that exits or stops draining stderr has no authority to
        // stall the VM control loop or panic the owner of a running guest.
        let _ = self.io.diagnostics.try_send(message);
    }

    #[cfg(unix)]
    pub(super) fn wait_for_data(&self, timeout: std::time::Duration) -> std::time::Duration {
        use std::os::fd::AsRawFd;
        use std::time::Duration;

        // A small socket buffer can fill between two consecutive reads. Wait
        // on the socket instead of sleeping through a whole monitor tick each
        // time. The supervisor still gets a turn after every bounded batch.
        let mut socket = libc::pollfd {
            fd: self.stream.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        // The stream is borrowed for the entire call and the array has one entry.
        let ready = unsafe { libc::poll(&mut socket, 1, millis) };
        if ready == 0 || (ready > 0 && socket.revents == libc::POLLIN) {
            Duration::ZERO
        } else {
            // A hangup must not cause a busy loop while QMP reports the exit.
            timeout
        }
    }

    pub fn output(&mut self) -> io::Result<()> {
        let mut buf = [0; 8192];
        // Bound work per turn. An abandoned output pipe must not disable
        // stop requests, force an unclean power cut or consume unbounded RAM.
        for _ in 0..64 {
            match self.stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if self.io.output.try_send(buf[..n].to_vec()).is_err() && !self.lost_output {
                        self.report("Guest console output was lost. The receiver is blocked or disconnected.".into());
                        self.lost_output = true;
                    }
                }
                Err(e) if pending(&e) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
