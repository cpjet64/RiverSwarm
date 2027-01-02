use super::{monitor::Monitor, platform, serial::Console};
use crate::vm::runtime::{ConsoleIo, Launch};
use std::{
    io::{self, Read},
    process::{Child, ChildStderr, Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(super) struct Process {
    pub child: Child,
    _control: platform::Control,
    stderr: Option<JoinHandle<String>>,
}

fn capture(mut pipe: ChildStderr) -> String {
    // Drain diagnostics continuously. Keep a bounded tail on failure.
    let mut buf = [0u8; 4096];
    let mut tail = Vec::new();
    while let Ok(n) = pipe.read(&mut buf) {
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&buf[..n]);
        if tail.len() > 8192 {
            tail.drain(..tail.len() - 8192);
        }
    }
    String::from_utf8_lossy(&tail)
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl Process {
    pub fn spawn(cmd: &mut Command, spec: &Launch<'_>) -> io::Result<Self> {
        let control = platform::prepare(cmd, spec.lease)?;
        let child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut process = Self {
            child,
            _control: control,
            stderr: None,
        };
        #[cfg(windows)]
        platform::attach(&process._control, &process.child)?;
        let pipe = process.child.stderr.take().expect("piped QEMU stderr");
        process.stderr = Some(
            thread::Builder::new()
                .name("qemu-errors".into())
                .spawn(move || capture(pipe))?,
        );
        Ok(process)
    }

    pub fn initialize(
        &mut self,
        port: Option<platform::Port>,
        input: Option<ConsoleIo>,
    ) -> Result<(Monitor, Option<Console>), String> {
        let console = match port.zip(input) {
            Some((port, input)) => {
                let stream = port
                    .connect(&mut self.child)
                    .map_err(|e| format!("Connecting to guest serial port: {e}"))?;
                Some(Console::new(stream, input))
            }
            None => None,
        };
        let mut qmp = Monitor::connect(
            self.child.stdin.take().expect("piped QEMU stdin"),
            self.child.stdout.take().expect("piped QEMU stdout"),
        )?;
        qmp.execute("cont")?;
        let status = qmp.execute("query-status")?;
        if status["running"] != true || status["status"] != "running" {
            return Err("QEMU did not enter the running state.".into());
        }
        Ok((qmp, console))
    }

    pub fn wait(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match self
                .child
                .try_wait()
                .map_err(|e| format!("Waiting for VM process: {e}"))?
            {
                Some(code) if code.success() => return Ok(()),
                Some(code) => return Err(format!("QEMU exited with {code}.")),
                None if Instant::now() >= deadline => {
                    return Err("QEMU failed to exit after shutdown.".into());
                }
                None => thread::sleep(Duration::from_millis(15)),
            }
        }
    }

    fn reap(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            #[cfg(target_os = "macos")]
            {
                // Give the guardian time to kill and reap its own child.
                self._control.cancel();
                let deadline = Instant::now() + Duration::from_secs(8);
                while Instant::now() < deadline {
                    if self.child.try_wait()?.is_some() {
                        return Ok(());
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            self.child.kill()?;
            self.child.wait()?;
        }
        Ok(())
    }

    pub fn failure(&mut self, error: String) -> String {
        if let Err(e) = self.reap() {
            return format!("{error} Cannot reap QEMU: {e}");
        }
        let detail = self
            .stderr
            .take()
            .and_then(|t| t.join().ok())
            .unwrap_or_default();
        if detail.is_empty() {
            error
        } else {
            format!("{error} {detail}")
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.reap().is_ok()
            && let Some(thread) = self.stderr.take()
        {
            let _ = thread.join();
        }
    }
}
