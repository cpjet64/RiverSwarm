use super::platform::{Stream, pending};
use std::{
    io::{self, Read, Write},
    sync::mpsc::Receiver,
};

pub(super) struct Console {
    stream: Stream,
    input: Receiver<Vec<u8>>,
    pending: Vec<u8>,
}

impl Console {
    pub fn new(stream: Stream, input: Receiver<Vec<u8>>) -> Self {
        Self {
            stream,
            input,
            pending: Vec::new(),
        }
    }

    pub fn pump(&mut self) -> Result<(), String> {
        self.output()
            .and_then(|_| self.input())
            .map_err(|e| format!("Guest serial I/O: {e}"))
    }

    fn input(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            let Ok(bytes) = self.input.try_recv() else {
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
        let mut stdout = io::stdout().lock();
        // Bound each turn so serial traffic cannot starve power controls.
        for _ in 0..64 {
            match self.stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => stdout.write_all(&buf[..n])?,
                Err(e) if pending(&e) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        stdout.flush()
    }
}
