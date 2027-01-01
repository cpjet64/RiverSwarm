use std::{
    io::{self, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    System::Threading::{CreateEventW, WaitForSingleObject},
};

use super::{
    app::{Outcome, Updater},
    diagnostic::Diagnostic,
    handoff::{self, StagedHelper},
    trust::{self, VerifiedPackage},
    wide,
};

const NO_WINDOW: u32 = 0x08000000;
const LIMIT: u64 = 512 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
const APPLY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const READY_TIMEOUT: Duration = Duration::from_secs(45);
type Capture = JoinHandle<io::Result<Vec<u8>>>;

struct Ready {
    name: String,
    handle: HANDLE,
}
impl Ready {
    fn new() -> Result<Self, String> {
        let mut bytes = [0u8; 16];
        let rc = unsafe {
            BCryptGenRandom(
                ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if rc < 0 {
            return Err("Could not create an update handshake.".into());
        }
        let suffix = u128::from_le_bytes(bytes);
        let name = format!("Local\\RiverSwarm.Update.{suffix:032x}");
        let handle = unsafe { CreateEventW(ptr::null(), 1, 0, wide(&name).as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(Self { name, handle })
    }

    fn signaled(&self) -> bool {
        unsafe { WaitForSingleObject(self.handle, 0) == WAIT_OBJECT_0 }
    }
}
impl Drop for Ready {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

fn bounded<R: Read>(mut stream: R) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    stream.by_ref().take(LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        io::copy(&mut stream, &mut io::sink())?;
        return Err(io::Error::other("The updater returned too much data."));
    }
    Ok(data)
}

fn collect(handle: Capture) -> Result<Vec<u8>, String> {
    handle
        .join()
        .map_err(|_| "Could not read the updater response.")?
        .map_err(|e| e.to_string())
}

fn response(data: &[u8]) -> Result<Outcome, String> {
    const INVALID: &str = "The updater returned an invalid release response.";
    let value: serde_json::Value =
        serde_json::from_slice(data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data))
            .map_err(|_| INVALID)?;
    if value["available"].as_bool().ok_or(INVALID)? {
        let version = value["version"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
            })
            .ok_or(INVALID)?;
        let notes = value["notes"]
            .as_str()
            .filter(|s| !s.contains('\0'))
            .ok_or(INVALID)?;
        Ok(Outcome::Offer {
            version: version.into(),
            notes: notes.into(),
        })
    } else {
        Ok(Outcome::Current)
    }
}

struct Job {
    child: Option<Child>,
    captures: Option<(Capture, Capture)>,
    ready: Option<Ready>,
    deadline: Instant,
    _verified: VerifiedPackage,
    _staged: Option<StagedHelper>,
    diagnostic: Option<Diagnostic>,
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some((out, err)) = self.captures.take() {
            let _ = out.join();
            let _ = err.join();
        }
    }
}

pub struct Worker {
    root: PathBuf,
    job: Option<Job>,
}
impl Worker {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            job: None,
        }
    }

    fn launch(&mut self, action: &str, version: Option<&str>) -> Result<(), String> {
        if self.job.is_some() {
            return Err("An update operation is already running.".into());
        }
        let recover = action == "Recover";
        let verified = if recover {
            trust::verify_recovery(&self.root)
        } else {
            trust::verify(&self.root)
        }
        .map_err(|e| format!("The package updater could not be verified. {e}"))?;
        let check = action == "Check";
        let staged = if check {
            None
        } else {
            Some(handoff::stage(verified.entry())?)
        };
        let mut cmd = Command::new(staged.as_ref().map_or(verified.entry(), StagedHelper::path));
        cmd.creation_flags(NO_WINDOW)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .args([
                "-Action",
                action,
                "-CurrentVersion",
                env!("CARGO_PKG_VERSION"),
            ]);
        if let Some(target) = version {
            cmd.args(["-ExpectedVersion", target]);
        }
        let ready = if check { None } else { Some(Ready::new()?) };
        let diagnostic = if let Some(event) = &ready {
            let diagnostic = Diagnostic::new(&event.name)?;
            cmd.arg("-WaitPid")
                .arg(std::process::id().to_string())
                .arg("-ReadyEvent")
                .arg(&event.name);
            cmd.stdout(Stdio::null()).stderr(diagnostic.writer()?);
            Some(diagnostic)
        } else {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            None
        };
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not start the updater: {e}"))?;
        let captures = if check {
            let out = child.stdout.take().expect("piped stdout");
            let err = child.stderr.take().expect("piped stderr");
            Some((
                thread::spawn(move || bounded(out)),
                thread::spawn(move || bounded(err)),
            ))
        } else {
            None
        };
        self.job = Some(Job {
            child: Some(child),
            captures,
            ready,
            deadline: Instant::now()
                + match action {
                    "Check" => CHECK_TIMEOUT,
                    "Apply" => APPLY_TIMEOUT,
                    _ => READY_TIMEOUT,
                },
            _verified: verified,
            _staged: staged,
            diagnostic,
        });
        Ok(())
    }

    pub fn recover(&mut self) -> Result<(), String> {
        self.launch("Recover", None)?;
        loop {
            if let Some(result) = self.poll() {
                return result.map(|_| ());
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
}

impl Updater for Worker {
    fn check(&mut self) -> Result<(), String> {
        self.launch("Check", None)
    }
    fn apply(&mut self, version: &str) -> Result<(), String> {
        self.launch("Apply", Some(version))
    }
    fn cancel(&mut self) {
        self.job = None;
    }

    fn poll(&mut self) -> Option<Result<Outcome, String>> {
        let job = self.job.as_mut()?;
        if job.ready.as_ref().is_some_and(Ready::signaled) {
            // The authenticated worker owns the update and is waiting for this process to exit.
            job.child.take();
            self.job = None;
            return Some(Ok(Outcome::HandedOff));
        }
        let status = match job.child.as_mut()?.try_wait() {
            Ok(Some(status)) => status,
            Ok(None) if Instant::now() < job.deadline => return None,
            Ok(None) => {
                self.cancel();
                return Some(Err("The updater timed out.".into()));
            }
            Err(error) => {
                self.cancel();
                return Some(Err(error.to_string()));
            }
        };
        let mut job = self.job.take()?;
        let code = status.code().unwrap_or(-1);
        let Some((out, err)) = job.captures.take() else {
            let detail = job
                .diagnostic
                .as_ref()
                .map(Diagnostic::detail)
                .unwrap_or_default();
            return Some(Err(format!(
                "The updater exited before accepting the handoff (code {code}). {detail}"
            )));
        };
        let stdout = collect(out);
        let stderr = collect(err);
        if !status.success() {
            let msg = stderr.unwrap_or_default();
            let detail = String::from_utf8_lossy(&msg)
                .trim()
                .chars()
                .take(350)
                .collect::<String>();
            return Some(Err(format!("Update check failed (code {code}). {detail}")));
        }
        Some(stdout.and_then(|data| response(&data)))
    }
}
