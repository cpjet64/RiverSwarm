use std::{
    fs::File,
    io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{JobObjects::*, Threading::CREATE_NO_WINDOW};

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

/// Local AF_UNIX console. There is no TCP listener, even on loopback.
/// Windows QEMU's legacy serial pipe can wedge its main loop on guest input.
pub(super) struct Port {
    listener: Option<uds_windows::UnixListener>,
    path: std::path::PathBuf,
}

pub(super) type Stream = uds_windows::UnixStream;

impl Port {
    pub fn configure(command: &mut Command, disk: &std::path::Path) -> Result<Self, String> {
        let root = disk.ancestors().nth(3).ok_or("Missing VM library.")?;
        let id = crate::vm::random_id()?;
        let path = root.join(format!("rs-{}", &id[..24]));
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let endpoint = path.strip_prefix(&cwd).unwrap_or(&path);
        let name = endpoint.to_str().ok_or("Use Unicode VM paths.")?;
        if name.len() >= 108 {
            return Err("Serial console needs a shorter path. Start the CLI from the library directory or set RIVERSWARM_HOME to a shorter private directory.".into());
        }
        let listener = uds_windows::UnixListener::bind(endpoint)
            .map_err(|e| format!("Cannot open the local serial socket: {e}"))?;
        let port = Self {
            listener: Some(listener),
            path: path.clone(),
        };
        port.listener
            .as_ref()
            .unwrap()
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        command
            .arg("-chardev")
            .arg(format!(
                "socket,id=rsconsole,path={},server=off",
                name.replace(',', ",,")
            ))
            .args(["-serial", "chardev:rsconsole"]);
        Ok(port)
    }

    pub fn connect(self, child: &mut Child) -> io::Result<Stream> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let listener = self.listener.as_ref().unwrap();
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    check_peer(&stream, child.id())?;
                    stream.set_nonblocking(true)?;
                    return Ok(stream);
                }
                Err(e) if pending(&e) && Instant::now() < deadline => {}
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

impl Drop for Port {
    fn drop(&mut self) {
        self.listener.take();
        let _ = std::fs::remove_file(&self.path);
    }
}

fn check_peer(stream: &Stream, expected: u32) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::*;
    let mut peer = 0u32;
    let mut count = 0;
    // Both output pointers refer to live u32 values. Only this accepted
    // local socket's kernel-reported PID can unlock the serial relay.
    if unsafe {
        WSAIoctl(
            stream.as_raw_socket() as SOCKET,
            SIO_AF_UNIX_GETPEERPID,
            ptr::null(),
            0,
            (&raw mut peer).cast(),
            4,
            &mut count,
            ptr::null_mut(),
            None,
        )
    } != 0
    {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    // Some Windows builds fill the PID but report zero bytes returned.
    // The zero-initialized output must equal this still-live, nonzero child.
    if !matches!(count, 0 | 4) || peer == 0 || peer != expected {
        return Err(io::Error::other(format!(
            "Serial console has an unexpected peer (pid={peer}, expected={expected}, bytes={count})."
        )));
    }
    Ok(())
}

pub(super) fn pending(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
}
