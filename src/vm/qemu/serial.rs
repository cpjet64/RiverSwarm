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
