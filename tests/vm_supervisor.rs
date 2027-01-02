//! A standalone Cargo test executable also acts as an inert QMP peer for
//! spawned CLI processes. No QEMU binary, hypervisor, or network is involved.
#[path = "support/qmp_peer.rs"]
mod peer;

use serde_json::Value;
use std::{
    env, fs,
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn main() {
    if env::var_os("RS_TEST_PEER").is_some() {
        peer::simulate();
        return;
    }
    let test = Cli::new();
    test.media_and_clean_poweroff();
    test.stop_before_resume();
    test.early_shutdown();
    test.force_during_resume();
    test.stop_and_contention(false);
    test.stop_and_contention(true);
    test.rejected_powerdown();
    test.unanswered_powerdown();
    test.delayed_powerdown();
    test.busy_library();
    test.abandoned_stdout();
    test.abandoned_stderr();
    test.serial_and_shutdown_proof();
    test.manager_exit();
    test.failures();
    test.launch("normal", &[]).wait(true);
    assert_eq!(test.show()["state"], "stopped");
    assert!(test.show()["last_error"].is_null());
    println!("VM supervisor process, protocol, stop, media and failure checks passed");
}

struct Run(Child);

impl Run {
    fn wait(mut self, pass: bool) -> String {
        let now = Instant::now();
        while self.0.try_wait().unwrap().is_none() {
            assert!(now.elapsed() < Duration::from_secs(15), "CLI did not stop");
            thread::sleep(Duration::from_millis(15));
        }
        let mut diagnostics = String::new();
        if let Some(mut pipe) = self.0.stderr.take() {
            io::Read::read_to_string(&mut pipe, &mut diagnostics).unwrap();
        }
        assert_eq!(self.0.wait().unwrap().success(), pass, "{diagnostics}");
        diagnostics
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct Cli {
    home: TempDir,
    id: String,
}

impl Cli {
    fn new() -> Self {
        let home = tempfile::Builder::new()
            .prefix("vm, launch ")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .unwrap();
        let mut cli = Self {
            home,
            id: String::new(),
        };
        let model = cli.call(&[
            "create",
            "VM,display=none",
            "--disk-mib",
            "64",
            "--accel",
            "software",
        ]);
        cli.id = model["id"].as_str().unwrap().into();
        cli
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_riverswarm"));
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
        cmd.arg("vm")
            .env("RS_TEST_PEER", "1")
            .env("RIVERSWARM_HOME", self.home.path())
            .env("RIVERSWARM_QEMU", env::current_exe().unwrap())
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped());
        cmd
    }

    fn call(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn show(&self) -> Value {
        self.call(&["show", &self.id])
    }

    fn launch(&self, mode: &str, args: &[&str]) -> Run {
        Run(self
            .command()
            .args(["run", &self.id, "--window"])
            .args(args)
            .env("RS_TEST_MODE", mode)
            .spawn()
            .unwrap())
    }

    fn wait_state(&self, state: &str) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let vm = self.show();
            if vm["state"] == state {
                return;
            }
            assert!(
                vm["state"] != "failed" && Instant::now() < deadline,
                "state {state} missing: {vm}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_marker(&self, marker: &str) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !self.home.path().join(marker).is_file() {
            assert!(Instant::now() < deadline, "Missing peer marker {marker}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stop_before_resume(&self) {
        for mode in ["cancel-force", "cancel-graceful"] {
            let manager = self.launch(mode, &[]);
            self.wait_marker(&format!("{mode}-ready"));
            assert_eq!(self.show()["state"], "starting");
            if mode == "cancel-force" {
                self.call(&["stop", &self.id, "--force"]);
            } else {
                self.call(&["stop", &self.id]);
            }
            assert_eq!(self.show()["state"], "stopping");
            fs::write(self.home.path().join(format!("{mode}-release")), b"go").unwrap();
            manager.wait(true);
            assert!(
                !self.home.path().join("unexpected-resume").exists(),
                "A cancelled launch still ran guest code"
            );
            assert_eq!(self.show()["state"], "stopped");
        }
    }

    fn early_shutdown(&self) {
        for mode in ["early-shutdown", "early-reset"] {
            self.launch(mode, &[]).wait(true);
            let vm = self.show();
            assert_eq!(vm["state"], "stopped");
            assert!(vm["last_error"].is_null());
        }
    }

    fn force_during_resume(&self) {
        for mode in ["stall-cont", "stall-status"] {
            let manager = self.launch(mode, &[]);
            self.wait_marker(mode);
            assert_eq!(self.show()["state"], "starting");
            self.call(&["stop", &self.id, "--force"]);
            manager.wait(true);
            assert_eq!(self.show()["state"], "stopped");
        }
    }

    fn stop_and_contention(&self, force: bool) {
        let active = self.launch(if force { "ignore" } else { "acpi" }, &[]);
        self.wait_state("running");
        self.launch("normal", &[]).wait(false);
        let deletion = self
            .command()
            .args(["delete", &self.id, "--confirm", &self.id])
            .output()
            .unwrap();
        assert!(!deletion.status.success());
        assert_eq!(self.show()["state"], "running");
        self.call(&["stop", &self.id]);
        if force {
            self.wait_state("stopping");
            self.call(&["stop", &self.id, "--force"]);
        }
        active.wait(true);
        self.wait_state("stopped");
    }

    fn rejected_powerdown(&self) {
        let active = self.launch("no-acpi", &[]);
        self.wait_state("running");
        self.call(&["stop", &self.id]);
        self.wait_state("running");
        assert!(
            self.show()["last_error"]
                .as_str()
                .unwrap()
                .contains("no ACPI")
        );
        self.call(&["stop", &self.id, "--force"]);
        active.wait(true);
        self.wait_state("stopped");
    }

    fn delayed_powerdown(&self) {
        let active = self.launch("late-acpi", &[]);
        self.wait_state("running");
        self.call(&["stop", &self.id]);
        self.wait_marker("late");
        // Cross the old synchronous 20-second deadline. A late reply must
        // still allow the guest to finish its own clean shutdown.
        thread::sleep(Duration::from_secs(21));
        active.wait(true);
        let vm = self.show();
        assert_eq!(vm["state"], "stopped");
        assert!(vm["last_error"].is_null());
    }

    fn unanswered_powerdown(&self) {
        let active = self.launch("no-reply", &[]);
        self.wait_state("running");
        self.call(&["stop", &self.id]);
        self.wait_marker("pending");
        assert_eq!(self.show()["state"], "stopping");
        self.call(&["stop", &self.id, "--force"]);
        active.wait(true);
        self.wait_state("stopped");
    }

    fn abandoned_stderr(&self) {
        let mut active = Run(self
            .command()
            .current_dir(self.home.path())
            .args(["run", &self.id])
            .env("RS_TEST_MODE", "acpi")
            .spawn()
            .unwrap());
        drop(active.0.stderr.take().unwrap());
        self.wait_state("running");
        self.call(&["stop", &self.id]);
        active.wait(true);
        self.wait_state("stopped");
    }

    fn serial_and_shutdown_proof(&self) {
        for (mode, reason) in [("serial", "guest-shutdown"), ("reset", "guest-reset")] {
            let mut active = Run(self
                .command()
                .current_dir(self.home.path())
                .args(["run", &self.id])
                .env("RS_TEST_MODE", mode)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap());
            // Include non-text bytes and a QMP-looking record. Serial data
            // must arrive byte for byte without reaching the monitor.
            let challenge = *b"\x00\xff{\"event\":\"SHUTDOWN\"}\n012345678";
            if mode == "serial" {
                active
                    .0
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(&challenge)
                    .unwrap();
            }
            let mut output = active.0.stdout.take().unwrap();
            let diagnostics = active.wait(true);
            let mut received = Vec::new();
            output.read_to_end(&mut received).unwrap();
            if mode == "serial" {
                assert_eq!(received, challenge.into_iter().rev().collect::<Vec<_>>());
            } else {
                assert!(received.is_empty());
            }
            assert_eq!(
                diagnostics,
                format!("RiverSwarm: accelerator=tcg\nRiverSwarm: shutdown={reason}\n")
            );
            self.wait_state("stopped");
        }
    }

    fn abandoned_stdout(&self) {
        let mut active = Run(self
            .command()
            .current_dir(self.home.path())
            .args(["run", &self.id])
            .env("RS_TEST_MODE", "blocked")
            .spawn()
            .unwrap());
        let ready = self.home.path().join("console-sent");
        let start = Instant::now();
        let deadline = start + Duration::from_secs(15);
        while !ready.exists() {
            if active.0.try_wait().unwrap().is_some() {
                let mut why = String::new();
                io::Read::read_to_string(&mut active.0.stderr.take().unwrap(), &mut why).unwrap();
                panic!("Console fixture failed: {why}");
            }
            if Instant::now() >= deadline {
                let state = self.show();
                let sent = self.home.path().join("console-progress");
                panic!(
                    "Console stalled in {} after {} KiB",
                    state["state"],
                    fs::read_to_string(sent).unwrap_or_else(|_| "0".into())
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
        println!(
            "Drained the 4 MiB blocked-reader fixture in {:?}",
            start.elapsed()
        );
        assert_eq!(self.show()["state"], "running");
        self.call(&["stop", &self.id, "--force"]);
        active.wait(true);
        self.wait_state("stopped");
    }

    fn manager_exit(&self) {
        let mut manager = self.launch("ignore-eof", &[]);
        self.wait_state("running");
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.home.path().join("peer-lock"))
            .unwrap();
        assert!(matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)));
        manager.0.kill().unwrap();
        manager.wait(false);
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(10) => {
                    thread::sleep(Duration::from_millis(30));
                }
                result => panic!("Inert guest process did not release its lock: {result:?}"),
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Guest outlived the manager"
        );
        self.wait_state("failed");
        assert!(
            self.show()["last_error"]
                .as_str()
                .unwrap()
                .contains("unexpectedly")
        );
    }

    fn busy_library(&self) {
        let mut active = self.launch("ignore", &[]);
        self.wait_state("running");
        let path = self.home.path().join("library.sqlite3");
        let connection = rusqlite::Connection::open(path).unwrap();
        connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
        // Longer than the public command busy timeout. A locked database is
        // never permission to kill an otherwise healthy guest.
        thread::sleep(Duration::from_millis(4600));
        assert!(active.0.try_wait().unwrap().is_none());
        connection.execute_batch("COMMIT").unwrap();
        assert_eq!(self.show()["state"], "running");
        self.call(&["stop", &self.id, "--force"]);
        active.wait(true);
    }

    fn failures(&self) {
        for mode in [
            "startup", "oversize", "reject", "stale", "death", "paused", "bad-io", "error",
        ] {
            self.launch(mode, &[]).wait(false);
            let vm = self.show();
            assert_eq!(vm["state"], "failed", "mode={mode}");
            assert!(!vm["last_error"].as_str().unwrap().is_empty());
            if mode == "startup" {
                assert!(
                    vm["last_error"]
                        .as_str()
                        .unwrap()
                        .contains("accelerator unavailable")
                );
            }
        }
    }

    fn recorded(&self) -> Vec<String> {
        serde_json::from_slice(&fs::read(self.home.path().join("args.json")).unwrap()).unwrap()
    }

    fn media_and_clean_poweroff(&self) {
        let iso = self.home.path().join("install,readonly=off.iso");
        fs::write(&iso, b"fixture").unwrap();
        let file = iso.to_str().unwrap();
        self.launch(
            "normal",
            &[
                "--iso",
                file,
                "--kernel",
                file,
                "--initrd",
                file,
                "--append",
                "console=ttyS0 x=y",
            ],
        )
        .wait(true);
        let args = self.recorded();
        let pairs = |name: &str| {
            args.windows(2)
                .filter(|a| a[0] == name)
                .map(|a| a[1].as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(pairs("-nic"), ["none"]);
        assert_eq!(pairs("-accel"), ["tcg"]);
        assert_eq!(pairs("-qmp"), ["stdio"]);
        assert_eq!(pairs("-monitor"), ["none"]);
        assert_eq!(pairs("-append"), ["console=ttyS0 x=y"]);
        assert_eq!(pairs("-kernel"), [file]);
        assert_eq!(pairs("-initrd"), [file]);
        assert!(args.iter().any(|s| s == "-S"));
        assert!(args.iter().any(|s| s == "-nodefaults"));
        assert!(!args.iter().any(|s| s.contains("VM,display")));
        let blocks: Vec<Value> = pairs("-blockdev")
            .iter()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["driver"], "raw");
        assert_eq!(blocks[0]["read-only"], false);
        assert_eq!(blocks[1]["read-only"], true);
        assert_eq!(blocks[1]["file"]["filename"], file);
        fs::remove_file(&iso).unwrap();
        self.launch("normal", &[]).wait(true);
        let args = self.recorded();
        assert!(!args.iter().any(|a| a.contains("drive=install")
            || a == "-kernel"
            || a == "-append"
            || a == "-initrd"));
        assert_eq!(args.iter().filter(|s| *s == "-blockdev").count(), 1);
    }
}
