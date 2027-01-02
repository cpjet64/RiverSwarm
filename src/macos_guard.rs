//! macOS has no PR_SET_PDEATHSIG. This private CLI mode runs as the
//! engine's direct parent. It watches a dedicated socket so neither serial
//! congestion nor an engine ignoring QMP EOF can orphan a running guest.
use std::{env, io, path::PathBuf, process::Command};

fn connected(fd: i32, timeout: i32) -> bool {
    let mut watch = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // The supervisor never sends bytes. EOF, a socket error or an invalid
    // descriptor is a reason to stop. No raw descriptor ownership is assumed.
    match unsafe { libc::poll(&mut watch, 1, timeout) } {
        0 => true,
        -1 => io::Error::last_os_error().kind() == io::ErrorKind::Interrupted,
        _ => false,
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (fd, engine) = args.split_last().ok_or("Missing guardian socket.")?;
    let fd = fd
        .parse::<i32>()
        .ok()
        .filter(|fd| *fd > 2)
        .ok_or("Invalid guardian socket.")?;
    let program = env::var_os("RIVERSWARM_QEMU")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or("Missing QEMU executable.")?;
    if engine.first().map(String::as_str) != Some("-no-user-config") || !connected(fd, 0) {
        return Err("Guardian disconnected before engine startup.".into());
    }
    // Only the guardian needs the watch descriptor. The private QMP stdio,
    // disk lease and optional serial descriptor pass through to the engine.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error().to_string());
    }
    let mut child = Command::new(program)
        .args(engine)
        .spawn()
        .map_err(|e| format!("Cannot start QEMU: {e}"))?;
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("QEMU exited with {status}.")),
            Err(e) => break format!("Cannot observe QEMU: {e}"),
            Ok(None) if !connected(fd, 40) => break "VM supervisor disconnected.".into(),
            Ok(None) => {}
        }
    };
    // Signal only our own unreaped child, never a PID obtained from a file.
    let _ = child.kill();
    child.wait().map_err(|e| format!("Cannot reap QEMU: {e}"))?;
    Err(result)
}
