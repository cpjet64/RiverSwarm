use std::{
    fs::File,
    io,
    os::unix::{io::AsRawFd, net::UnixStream, process::CommandExt},
    process::{Child, Command},
};

pub(super) struct Control {
    #[cfg(target_os = "macos")]
    owner: UnixStream,
    #[cfg(target_os = "macos")]
    _guard: UnixStream,
}

#[cfg(target_os = "macos")]
impl Control {
    pub fn cancel(&self) {
        let _ = self.owner.shutdown(std::net::Shutdown::Both);
    }
}

pub(super) type Stream = UnixStream;

fn preserve(fd: i32) -> io::Result<()> {
    // Called only in the child, after fork and before exec. The descriptors are
    // held by the parent across spawn. fcntl is async-signal-safe.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn prepare(command: &mut Command, lease: &File) -> io::Result<Control> {
    let fd = lease.as_raw_fd();
    #[cfg(target_os = "linux")]
    let parent = std::process::id();
    #[cfg(target_os = "macos")]
    let (owner, guard) = UnixStream::pair()?;
    #[cfg(target_os = "macos")]
    let watch = guard.as_raw_fd();
    #[cfg(target_os = "macos")]
    command.arg(watch.to_string());
    // Only async-signal-safe operations in the forked process. Retaining the
    // lease also protects disks on hosts without a parent-death signal.
    unsafe {
        command.pre_exec(move || {
            #[cfg(target_os = "linux")]
            {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
            }
            #[cfg(target_os = "macos")]
            preserve(watch)?;
            preserve(fd)
        });
    }
    Ok(Control {
        #[cfg(target_os = "macos")]
        owner,
        #[cfg(target_os = "macos")]
        _guard: guard,
    })
}

pub(super) struct Port {
    relay: UnixStream,
    _guest: UnixStream,
}

impl Port {
    pub fn configure(command: &mut Command, _disk: &std::path::Path) -> Result<Self, String> {
        let (relay, guest) = UnixStream::pair().map_err(|e| format!("Serial socket pair: {e}"))?;
        let fd = guest.as_raw_fd();
        command
            .arg("-chardev")
            .arg(format!("socket,id=rsconsole,fd={fd}"))
            .args(["-serial", "chardev:rsconsole"]);
        // The Port owns the descriptor until after spawn. The sole child-side
        // operation clears close-on-exec on this one console handle.
        unsafe {
            command.pre_exec(move || preserve(fd));
        }
        Ok(Self {
            relay,
            _guest: guest,
        })
    }

    pub fn connect(self, _child: &mut Child) -> io::Result<Stream> {
        self.relay.set_nonblocking(true)?;
        Ok(self.relay)
    }
}

pub(super) fn pending(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
}
