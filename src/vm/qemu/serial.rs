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

    pub fn output(&mut self) -> io::Result<()> {
        let mut buf = [0; 8192];
        // Bound work per turn. An abandoned output pipe must not disable
        // stop requests, force an unclean power cut or consume unbounded RAM.
        for _ in 0..64 {
            match self.stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if self.io.output.try_send(buf[..n].to_vec()).is_err() && !self.lost_output {
                        eprintln!(
                            "Guest console output was lost. The receiver is blocked or disconnected."
                        );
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
