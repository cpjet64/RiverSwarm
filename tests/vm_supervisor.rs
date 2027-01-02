//! A standalone Cargo test executable also acts as an inert QMP peer for
//! spawned CLI processes. No QEMU binary, hypervisor, or network is involved.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn main() {
    if env::var_os("RS_TEST_PEER").is_some() {
        simulate();
        return;
    }
    let test = Cli::new();
    test.media_and_clean_poweroff();
    test.stop_and_contention(false);
    test.stop_and_contention(true);
    test.rejected_powerdown();
    test.busy_library();
    test.abandoned_stdout();
    test.failures();
    test.launch("normal", &[]).wait(true);
    assert_eq!(test.show()["state"], "stopped");
    assert!(test.show()["last_error"].is_null());
    println!("VM supervisor process, protocol, stop, media and failure checks passed");
}

fn send(value: Value) {
    println!("{value}");
    io::stdout().flush().unwrap();
}

#[cfg(windows)]
fn serial(args: &[String]) -> impl Write {
    let cfg = args.windows(2).find(|pair| pair[0] == "-chardev").unwrap();
    let path = cfg[1]
        .strip_prefix("socket,id=rsconsole,path=")
        .unwrap()
        .strip_suffix(",server=off")
        .unwrap()
        .replace(",,", ",");
    uds_windows::UnixStream::connect(path).unwrap()
}

#[cfg(unix)]
fn serial(args: &[String]) -> impl Write {
    use std::os::fd::FromRawFd;
    let cfg = args.windows(2).find(|pair| pair[0] == "-chardev").unwrap();
    let fd: i32 = cfg[1]
        .strip_prefix("socket,id=rsconsole,fd=")
        .unwrap()
        .parse()
        .unwrap();
    assert!(fd > 2);
    // The caller intentionally inherits its socket-pair endpoint across exec.
    // This fixture takes ownership exactly once.
    unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) }
}

fn simulate() {
    let mode = env::var("RS_TEST_MODE").unwrap();
    assert_eq!(env::args().nth(1).as_deref(), Some("-no-user-config"));
    let home = env::var_os("RIVERSWARM_HOME").unwrap();
    let args = env::args().skip(1).collect::<Vec<_>>();
    fs::write(
        std::path::Path::new(&home).join("args.json"),
        serde_json::to_vec(&args).unwrap(),
    )
    .unwrap();
    if mode == "startup" {
        eprintln!("accelerator unavailable");
        std::process::exit(12);
    }
    if mode == "oversize" {
        println!("{}", "1".repeat(200_000));
        return;
    }
    let mut stream = (mode == "blocked").then(|| serial(&args));
    send(json!({"QMP":{"version":{"qemu":{"major":11,"minor":0,"micro":0}}}}));
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let cmd = msg["execute"].as_str().unwrap();
        match cmd {
            "quit" => return,
            "cont" if mode == "reject" => send(json!({"error":{"desc":"denied"},"id":id})),
            "cont" if mode == "stale" => send(json!({"return":{},"id":0})),
            "qmp_capabilities" | "cont" => send(json!({"return":{},"id":id})),
            "system_powerdown" if mode == "no-acpi" => {
                send(json!({"error":{"desc":"no ACPI"},"id":id}))
            }
            "system_powerdown" => {
                send(json!({"event":"POWERDOWN"}));
                send(json!({"return":{},"id":id}));
                if mode == "acpi" {
                    shutdown("guest-shutdown");
                }
            }
            "query-status" => {
                send(json!({"event":"RESUME"}));
                send(json!({"return":{"status":"running","running":mode!="paused"},"id":id}));
                match mode.as_str() {
                    "blocked" => {
                        stream
                            .as_mut()
                            .unwrap()
                            .write_all(&vec![0x41; 4 * 1024 * 1024])
                            .unwrap();
                        fs::write(std::path::Path::new(&home).join("console-sent"), b"ok").unwrap();
                    }
                    "normal" => shutdown("guest-shutdown"),
                    "death" => return,
                    "bad-io" => send(json!({"event":"BLOCK_IO_ERROR"})),
                    "error" => shutdown("host-error"),
                    _ => {}
                }
            }
            other => panic!("unexpected request {other}"),
        }
    }
    panic!("lost parent");
}

fn shutdown(reason: &str) {
    send(json!({"event":"SHUTDOWN","data":{"reason":reason}}));
}

struct Run(Child);

impl Run {
    fn wait(mut self, pass: bool) {
        let now = Instant::now();
        while self.0.try_wait().unwrap().is_none() {
            assert!(now.elapsed() < Duration::from_secs(15), "CLI did not stop");
            thread::sleep(Duration::from_millis(15));
        }
        let mut diagnostics = String::new();
        io::Read::read_to_string(&mut self.0.stderr.take().unwrap(), &mut diagnostics).unwrap();
        assert_eq!(self.0.wait().unwrap().success(), pass, "{diagnostics}");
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

    fn abandoned_stdout(&self) {
        let mut active = Run(self
            .command()
            .current_dir(self.home.path())
            .args(["run", &self.id])
            .env("RS_TEST_MODE", "blocked")
            .spawn()
            .unwrap());
        let ready = self.home.path().join("console-sent");
        let deadline = Instant::now() + Duration::from_secs(15);
        while !ready.exists() {
            if active.0.try_wait().unwrap().is_some() {
                let mut why = String::new();
                io::Read::read_to_string(&mut active.0.stderr.take().unwrap(), &mut why).unwrap();
                panic!("Console fixture failed: {why}");
            }
            assert!(
                Instant::now() < deadline,
                "Console failed to drain the engine"
            );
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(self.show()["state"], "running");
        self.call(&["stop", &self.id, "--force"]);
        active.wait(true);
        self.wait_state("stopped");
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
