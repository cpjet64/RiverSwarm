//! Only the supervisor holds QMP. It uses private child stdio, never a
//! network port. A guest's serial bytes cannot be parsed as monitor commands.
use super::GuestEvent;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, ChildStdout},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const LIMIT: u64 = 128 * 1024;
const STARTUP: Duration = Duration::from_secs(20);
type Message = Result<Value, String>;

fn read_message(input: &mut impl BufRead) -> Message {
    let mut bytes = Vec::new();
    let count = input
        .take(LIMIT)
        .read_until(b'\n', &mut bytes)
        .map_err(|e| format!("Reading QMP: {e}"))?;
    if count == 0 {
        return Err("QEMU closed its control channel.".into());
    }
    if !bytes.ends_with(b"\n") {
        return Err("Truncated or oversized QMP message.".into());
    }
    // Windows QEMU can announce the accelerator on stdout before the greeting.
    if bytes.starts_with(b"Windows Hypervisor Platform accelerator is operational")
        || bytes.starts_with(b"WHPX:")
    {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid QMP message: {e}"))
}

enum Pending {
    Resume(u32),
    Status(u32),
}

pub(super) struct Monitor {
    startup: Option<(Pending, Instant)>,
    input: ChildStdin,
    messages: Receiver<Message>,
    next: u32,
    shutdown: Option<&'static str>,
    powerdown: Option<u32>,
}

impl Monitor {
    pub fn connect(input: ChildStdin, output: ChildStdout) -> Result<Self, String> {
        let (sender, messages) = mpsc::sync_channel(32);
        thread::Builder::new()
            .name("qemu-monitor".into())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                loop {
                    let msg = read_message(&mut reader);
                    let end = msg.is_err();
                    if sender.send(msg).is_err() || end {
                        break;
                    }
                }
            })
            .map_err(|e| format!("Cannot start QMP reader: {e}"))?;
        let mut channel = Self {
            input,
            messages,
            next: 1,
            startup: None,
            shutdown: None,
            powerdown: None,
        };
        let hello = channel.next_reply(Instant::now() + STARTUP)?;
        if !hello["QMP"]["version"]["qemu"].is_object() {
            return Err("Expected a QEMU control greeting.".into());
        }
        let id = channel.send("qmp_capabilities")?;
        let reply = channel.next_reply(Instant::now() + STARTUP)?;
        Self::response("qmp_capabilities", id, reply)?;
        Ok(channel)
    }

    fn event(&mut self, msg: &Value) -> Result<bool, String> {
        if msg.is_null() {
            return Ok(true);
        }
        let Some(event) = msg["event"].as_str() else {
            return Ok(false);
        };
        match event {
            "SHUTDOWN" => {
                let cause = msg["data"]["reason"].as_str().unwrap_or("unknown");
                if !matches!(cause, "guest-shutdown" | "guest-reset") {
                    return Err(format!("Unexpected QEMU shutdown: {cause}"));
                }
                self.shutdown = Some(if cause == "guest-shutdown" {
                    "guest-shutdown"
                } else {
                    "guest-reset"
                });
            }
            "GUEST_PANICKED" | "BLOCK_IO_ERROR" | "WATCHDOG" | "MEMORY_FAILURE" => {
                return Err(format!("Guest failure reported by QEMU: {event}"));
            }
            _ => {}
        }
        Ok(true)
    }

    fn next_reply(&mut self, deadline: Instant) -> Message {
        while Instant::now() < deadline {
            let msg = self
                .messages
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|e| format!("Waiting for QEMU: {e}"))??;
            if !self.event(&msg)? {
                return Ok(msg);
            }
        }
        Err("QEMU control response timed out.".into())
    }

    fn send(&mut self, verb: &str) -> Result<u32, String> {
        let id = self.next;
        self.next += 1;
        writeln!(self.input, "{}", json!({"execute":verb,"id":id}))
            .and_then(|_| self.input.flush())
            .map_err(|e| format!("Sending {verb} to QEMU: {e}"))?;
        Ok(id)
    }

    fn response(verb: &str, id: u32, mut reply: Value) -> Message {
        if reply["id"] != id {
            return Err(format!("Mismatched QMP response to {verb}."));
        }
        if let Some(error) = reply["error"]["desc"].as_str() {
            return Err(format!("QEMU rejected {verb}: {error}"));
        }
        reply
            .get_mut("return")
            .map(Value::take)
            .ok_or_else(|| format!("Invalid response to {verb}."))
    }

    pub fn resume(&mut self) -> Result<(), String> {
        let id = self.send("cont")?;
        self.startup = Some((Pending::Resume(id), Instant::now() + STARTUP));
        Ok(())
    }

    fn reply(&mut self, msg: Value) -> Result<GuestEvent, String> {
        let Some((pending, _)) = self.startup.take() else {
            return self.shutdown_reply(&msg);
        };
        match pending {
            Pending::Resume(id) => {
                Self::response("cont", id, msg)?;
                let query = self.send("query-status")?;
                self.startup = Some((Pending::Status(query), Instant::now() + STARTUP));
                Ok(GuestEvent::Starting)
            }
            Pending::Status(id) => {
                let status = Self::response("query-status", id, msg)?;
                if status["running"] != true || status["status"] != "running" {
                    return Err("QEMU did not enter the running state.".into());
                }
                Ok(GuestEvent::Running)
            }
        }
    }

    pub fn power_off(&mut self) -> Result<(), String> {
        self.send("quit").map(|_| ())
    }

    pub fn request_shutdown(&mut self) -> Result<(), String> {
        // ACPI is asynchronous. Keep accepting events and explicit force
        // requests while the engine or guest delays its response.
        if self.powerdown.is_none() {
            self.powerdown = Some(self.send("system_powerdown")?);
        }
        Ok(())
    }

    fn shutdown_reply(&mut self, reply: &Value) -> Result<GuestEvent, String> {
        let Some(id) = self.powerdown.take() else {
            return Err("Unsolicited QMP response.".into());
        };
        if reply["id"] != id {
            return Err("Mismatched QMP response to system_powerdown.".into());
        }
        if reply.get("return").is_some() {
            return Ok(GuestEvent::Running);
        }
        let error = reply["error"]["desc"]
            .as_str()
            .unwrap_or("Unexpected response.");
        Ok(GuestEvent::ShutdownRejected(format!(
            "QEMU rejected system_powerdown: {error}"
        )))
    }

    pub fn poll(&mut self, delay: Duration) -> Result<GuestEvent, String> {
        if self.shutdown.is_none() {
            match self.messages.recv_timeout(delay) {
                Ok(msg) => {
                    let msg = msg?;
                    if !self.event(&msg)? {
                        return self.reply(msg);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("QEMU monitor disconnected.".into());
                }
            }
        }
        if let Some(reason) = self.shutdown {
            return Ok(GuestEvent::Shutdown(reason));
        }
        if let Some((_, deadline)) = &self.startup {
            if Instant::now() >= *deadline {
                return Err("QEMU startup response timed out.".into());
            }
            return Ok(GuestEvent::Starting);
        }
        Ok(GuestEvent::Running)
    }
}
