//! Inert QMP and serial peer used by the supervisor process tests.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    thread,
    time::Duration,
};

fn serial_exchange(stream: &mut (impl Read + Write)) {
    let mut challenge = [0u8; 32];
    stream.read_exact(&mut challenge).unwrap();
    challenge.reverse();
    stream.write_all(&challenge).unwrap();
}

fn send(value: Value) {
    println!("{value}");
    io::stdout().flush().unwrap();
}

#[cfg(windows)]
fn serial(args: &[String]) -> impl Read + Write {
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
fn serial(args: &[String]) -> impl Read + Write {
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

fn hold_after_parent_exit(home: &std::ffi::OsStr) -> fs::File {
    let lease = fs::File::create_new(std::path::Path::new(home).join("peer-lock")).unwrap();
    lease.try_lock().unwrap();
    lease
}

fn after_resume(mode: &str, home: &std::ffi::OsStr, stream: Option<&mut (impl Read + Write)>) {
    match mode {
        "blocked" => {
            let stream = stream.unwrap();
            let root = std::path::Path::new(home);
            let data = vec![0x41; 256 * 1024];
            for chunk in 1..=16 {
                stream.write_all(&data).unwrap();
                fs::write(root.join("console-progress"), (chunk * 256).to_string()).unwrap();
            }
            fs::write(root.join("console-sent"), b"ok").unwrap();
        }
        "serial" => {
            serial_exchange(stream.unwrap());
            shutdown("guest-shutdown");
        }
        "reset" => shutdown("guest-reset"),
        "normal" => shutdown("guest-shutdown"),
        "death" => std::process::exit(0),
        "bad-io" => send(json!({"event":"BLOCK_IO_ERROR"})),
        "error" => shutdown("host-error"),
        _ => {}
    }
}

fn pause_start(home: &std::ffi::OsStr, mode: &str) {
    let root = std::path::Path::new(home);
    fs::write(root.join(format!("{mode}-ready")), b"paused").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !root.join(format!("{mode}-release")).is_file() {
        assert!(
            std::time::Instant::now() < deadline,
            "startup was not released"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn handle_start(cmd: &str, mode: &str, home: &std::ffi::OsStr, id: &Value) {
    let root = std::path::Path::new(home);
    match (cmd, mode) {
        ("cont", "reject") => send(json!({"error":{"desc":"denied"},"id":id})),
        ("cont", "stale") => send(json!({"return":{},"id":0})),
        ("cont", "stall-cont") => fs::write(root.join("stall-cont"), b"pending").unwrap(),
        _ => {
            if mode.starts_with("cancel-") {
                if cmd == "qmp_capabilities" {
                    pause_start(home, mode);
                } else {
                    fs::write(root.join("unexpected-resume"), b"cont").unwrap();
                }
            }
            send(json!({"return":{},"id":id}));
        }
    }
}

pub(super) fn simulate() {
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
    assert!(
        args.iter().any(|arg| arg == "-S"),
        "The guest must start paused"
    );
    let held = (mode == "ignore-eof").then(|| hold_after_parent_exit(&home));
    let mut stream = args.iter().any(|s| s == "-chardev").then(|| serial(&args));
    send(json!({"QMP":{"version":{"qemu":{"major":11,"minor":0,"micro":0}}}}));
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let cmd = msg["execute"].as_str().unwrap();
        match cmd {
            "quit" => return,
            "cont" | "qmp_capabilities" => handle_start(cmd, &mode, &home, id),
            "query-status" if mode == "stall-status" => {
                fs::write(std::path::Path::new(&home).join("stall-status"), b"pending").unwrap();
            }
            "query-status" if mode.starts_with("early-") => {
                shutdown(if mode == "early-reset" {
                    "guest-reset"
                } else {
                    "guest-shutdown"
                });
                send(json!({"return":{"status":"shutdown","running":false},"id":id}));
            }
            "system_powerdown" if mode == "late-acpi" => {
                fs::write(std::path::Path::new(&home).join("late"), b"waiting").unwrap();
                thread::sleep(Duration::from_secs(21));
                send(json!({"return":{},"id":id}));
                shutdown("guest-shutdown");
            }
            "system_powerdown" if mode == "no-acpi" => {
                send(json!({"error":{"desc":"no ACPI"},"id":id}))
            }
            "system_powerdown" if mode == "no-reply" => {
                fs::write(std::path::Path::new(&home).join("pending"), b"waiting").unwrap();
            }
            "system_powerdown" => {
                send(json!({"event":"POWERDOWN"}));
                send(json!({"return":{},"id":id}));
                if mode == "acpi" || mode.starts_with("cancel-") {
                    shutdown("guest-shutdown");
                }
            }
            "query-status" => {
                send(json!({"event":"RESUME"}));
                send(json!({"return":{"status":"running","running":mode!="paused"},"id":id}));
                after_resume(&mode, &home, stream.as_mut());
            }
            other => panic!("unexpected request {other}"),
        }
    }
    if held.is_some() {
        // Bound the fixture even if containment regresses.
        thread::sleep(Duration::from_secs(7));
        return;
    }
    panic!("lost parent");
}

fn shutdown(reason: &str) {
    send(json!({"event":"SHUTDOWN","data":{"reason":reason}}));
}
