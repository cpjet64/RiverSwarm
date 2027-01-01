#![cfg(all(windows, target_arch = "x86_64"))]

use std::{
    env, fs,
    io::{self, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{self, Child, Command, Stdio},
    ptr, thread,
    time::{Duration, Instant, SystemTime},
};

use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject,
        },
        Threading::{CREATE_NO_WINDOW, CreateEventW, WaitForSingleObject},
    },
};

use super::authorize;

const FIXTURE: &str = "native_handoff_fixture_worker";
const ROLE: &str = "RIVERSWARM_HANDOFF_TEST_ROLE";
const FIXTURE_ROOT: &str = "RIVERSWARM_HANDOFF_TEST_ROOT";
const PARENT_PID: &str = "RIVERSWARM_HANDOFF_TEST_PID";
const EVENT_NAME: &str = "RIVERSWARM_HANDOFF_TEST_EVENT";
const UPDATER: &str = "RIVERSWARM_HANDOFF_TEST_UPDATER";
const DECOY_PID: &str = "RIVERSWARM_HANDOFF_TEST_DECOY_PID";
const DEADLINE: Duration = Duration::from_secs(25);

fn unique_id() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        ^ (u128::from(process::id()) << 96)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&parent).unwrap();
        let root = parent.join(format!("handoff-test-{:032x}", unique_id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("other/riverswarm-desktop.exe"));
        let _ = fs::remove_dir(self.0.join("other"));
        for name in ["riverswarm-desktop.exe", "rejected", "finished"] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

struct ProcessTree(OwnedHandle);

impl ProcessTree {
    fn new() -> Self {
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        assert!(!raw.is_null(), "{}", io::Error::last_os_error());
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
        Self(job)
    }

    fn assign(&self, child: &Child) -> io::Result<()> {
        let ok = unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn active(&self) -> u32 {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut accounting).cast(),
                size_of_val(&accounting) as u32,
                ptr::null_mut(),
            )
        };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
        accounting.ActiveProcesses
    }
}

fn fixture_command(path: &Path, role: &str) -> Command {
    let mut command = Command::new(path);
    command
        .creation_flags(CREATE_NO_WINDOW)
        .args([FIXTURE, "--nocapture", "--test-threads=1"])
        .env(ROLE, role);
    command
}

fn create_event(name: &str) -> OwnedHandle {
    let wide: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
    let raw = unsafe { CreateEventW(ptr::null(), 1, 0, wide.as_ptr()) };
    assert!(!raw.is_null(), "{}", io::Error::last_os_error());
    let error = unsafe { GetLastError() };
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    assert_ne!(error, ERROR_ALREADY_EXISTS);
    event
}

#[test]
fn accepts_only_the_live_desktop_parent_and_waits_for_its_exit() {
    let scratch = Scratch::new();
    let job = ProcessTree::new();
    let updater = env::current_exe().unwrap();
    let desktop = scratch.0.join("riverswarm-desktop.exe");
    fs::copy(&updater, &desktop).unwrap();
    fs::create_dir(scratch.0.join("other")).unwrap();
    fs::copy(&updater, scratch.0.join("other/riverswarm-desktop.exe")).unwrap();
    let mut child = fixture_command(&desktop, "desktop")
        .env(FIXTURE_ROOT, &scratch.0)
        .env(UPDATER, &updater)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // The desktop cannot launch the updater until its whole tree is in the job.
    if let Err(error) = job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        panic!("could not contain handoff fixture: {error}");
    }
    child.stdin.take().unwrap().write_all(b"G").unwrap();
    let until = Instant::now() + DEADLINE;
    while job.active() != 0 {
        assert!(
            Instant::now() < until,
            "handoff fixture exceeded its deadline"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(fs::read(scratch.0.join("rejected")).unwrap(), b"rejected");
    assert_eq!(fs::read(scratch.0.join("finished")).unwrap(), b"finished");
}

#[test]
fn native_handoff_fixture_worker() {
    let Ok(role) = env::var(ROLE) else { return };
    let root = PathBuf::from(env::var_os(FIXTURE_ROOT).unwrap());
    match role.as_str() {
        "desktop" => run_desktop(&root),
        "updater" => run_updater(&root),
        "decoy" => {
            // EOF arrives when the fixture desktop has completed its checks.
            let mut input = [0];
            assert_eq!(io::stdin().read(&mut input).unwrap(), 0);
        }
        _ => panic!("unknown handoff fixture role"),
    }
}

fn run_desktop(root: &Path) {
    let mut gate = [0];
    io::stdin().read_exact(&mut gate).unwrap();
    assert_eq!(gate, *b"G");
    let name = format!("Local\\RiverSwarm.Update.{:032x}", unique_id());
    let ready = create_event(&name);
    let unrelated = create_event(&name.replace(".Update.", ".Other."));
    let mut decoy = fixture_command(&env::current_exe().unwrap(), "decoy")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let updater = PathBuf::from(env::var_os(UPDATER).unwrap());
    let mut child = fixture_command(&updater, "updater")
        .env(EVENT_NAME, name)
        .env(PARENT_PID, process::id().to_string())
        .env(DECOY_PID, decoy.id().to_string())
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    assert_eq!(
        unsafe { WaitForSingleObject(ready.as_raw_handle(), 15_000) },
        WAIT_OBJECT_0,
        "updater did not announce a successful handoff"
    );
    assert_eq!(fs::read(root.join("rejected")).unwrap(), b"rejected");
    assert_eq!(
        unsafe { WaitForSingleObject(unrelated.as_raw_handle(), 0) },
        windows_sys::Win32::Foundation::WAIT_TIMEOUT
    );
    drop(decoy.stdin.take());
    assert_eq!(
        unsafe { WaitForSingleObject(decoy.as_raw_handle(), 3_000) },
        WAIT_OBJECT_0
    );
    assert!(decoy.wait().unwrap().success());
    // A successful signal must still hold the updater until this process exits.
    assert_eq!(
        unsafe { WaitForSingleObject(child.as_raw_handle(), 200) },
        windows_sys::Win32::Foundation::WAIT_TIMEOUT
    );
    assert!(child.try_wait().unwrap().is_none());
    assert!(!root.join("finished").exists());
}

fn run_updater(root: &Path) {
    let pid = env::var(PARENT_PID).unwrap().parse().unwrap();
    let name = env::var(EVENT_NAME).unwrap();
    let decoy = env::var(DECOY_PID).unwrap().parse().unwrap();
    assert!(authorize(root, process::id(), &name).is_err());
    assert!(authorize(root, decoy, &name).is_err());
    assert!(authorize(&root.join("other"), pid, &name).is_err());
    assert!(authorize(root, pid, &name.replace(".Update.", ".Other.")).is_err());
    fs::write(root.join("rejected"), b"rejected").unwrap();
    let stale = authorize(root, pid, &name).unwrap();
    authorize(root, pid, &name)
        .unwrap()
        .signal_and_wait()
        .unwrap();
    assert!(stale.signal_and_wait().is_err());
    fs::write(root.join("finished"), b"finished").unwrap();
}
