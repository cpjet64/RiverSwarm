use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::{JobObjects::*, Pipes::*, Threading::CREATE_NO_WINDOW},
};

pub(super) type Control = OwnedHandle;

pub(super) fn prepare(cmd: &mut Command, _lease: &File) -> io::Result<Control> {
    cmd.creation_flags(CREATE_NO_WINDOW);
    // Unnamed and non-inheritable. A process crash closes the last job handle.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // The handle came from CreateJobObjectW and is owned only here.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // The job remains live, and the buffer and length have the required type.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub(super) fn attach(job: &Control, child: &Child) -> io::Result<()> {
    // Both handles remain valid. No PID lookup or unrelated process is used.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) struct Port(String);
pub(super) type Stream = File;

impl Port {
    pub fn configure(command: &mut Command) -> Result<Self, String> {
        let name = format!("riverswarm-{}", crate::vm::random_id()?);
        command.arg("-serial").arg(format!("pipe:{name}"));
        Ok(Self(format!(r"\\.\pipe\{name}")))
    }

    pub fn connect(self, child: &mut Child) -> io::Result<Stream> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let result = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(&self.0);
            match result {
                Ok(pipe) => {
                    configure_pipe(&pipe, child.id())?;
                    return Ok(pipe);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {}
                Err(e) => return Err(e),
            }
            if let Some(status) = child.try_wait()? {
                return Err(io::Error::other(format!(
                    "QEMU exited during startup ({status})."
                )));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn configure_pipe(pipe: &File, expected_pid: u32) -> io::Result<()> {
    let handle = pipe.as_raw_handle();
    let mut pid = 0;
    // The pipe is open. Verify the peer before any serial data can flow.
    if unsafe { GetNamedPipeServerProcessId(handle, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if pid != expected_pid {
        return Err(io::Error::other(
            "Serial pipe belongs to a different process.",
        ));
    }
    let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
    // Only this client handle becomes nonblocking.
    if unsafe { SetNamedPipeHandleState(handle, &mode, ptr::null(), ptr::null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn pending(error: &io::Error) -> bool {
    error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_NO_DATA as i32)
}
