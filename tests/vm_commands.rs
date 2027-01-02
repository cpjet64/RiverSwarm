use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Output},
};

fn invoke(home: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_riverswarm"));
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    command
        .env("RIVERSWARM_HOME", home)
        // No command in this suite may start a real engine.
        .env("RIVERSWARM_QEMU", home.join("absent-engine.exe"))
        .arg("vm")
        .args(args)
        .output()
        .unwrap()
}

fn success(home: &Path, args: &[&str]) -> Value {
    let response = invoke(home, args);
    assert!(
        response.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&response.stderr)
    );
    serde_json::from_slice(&response.stdout).unwrap()
}

#[test]
fn cli_round_trip_is_json_and_removal_requires_the_matching_identity() {
    let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = root.path().join("private library");
    assert_eq!(success(&home, &["list"]), serde_json::json!([]));
    let vm = success(
        &home,
        &[
            "create",
            "開発 1",
            "--cpus",
            "2",
            "--memory-mib",
            "768",
            "--disk-mib",
            "64",
            "--accel",
            "software",
        ],
    );
    let id = vm["id"].as_str().unwrap();
    assert_eq!(
        vm,
        serde_json::json!({"name":"開発 1","id":id,"cpus":2,"memory_mib":768,
        "disk_mib":64,"accel":"software","state":"stopped","last_error":null})
    );
    assert_eq!(success(&home, &["show", id]), vm);
    for args in [
        vec!["delete", id],
        vec!["delete", id, "--confirm", "1"],
        vec!["stop", id],
        vec!["stop", id, "--wrong"],
        vec!["run", id, "--unexpected"],
    ] {
        assert!(!invoke(&home, &args).status.success());
        assert_eq!(success(&home, &["show", id]), vm);
    }
    assert_eq!(
        success(&home, &["delete", id, "--confirm", id])["deleted"],
        id
    );
    assert_eq!(success(&home, &["list"]), serde_json::json!([]));
}

#[test]
fn invalid_creation_never_allocates_storage() {
    let temp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = temp.path().join("not-created");
    for args in [
        &["create", " "][..],
        &["create", "a", "--disk-mib", "-1"],
        &["create", "a", "--cpus", "1", "--cpus", "2"],
        &["create", "a", "--memory-mib", "127"],
        &["create", "a", "--accel", "auto"],
        &["create", "a", "--cpus"],
        &["create", "--cpus", "1"],
        &["create", "a", "--disk", "/external"],
    ] {
        assert!(!invoke(&home, args).status.success());
        assert!(!home.exists());
    }
}

#[test]
fn missing_backend_is_a_failure_and_preserves_the_vm() {
    let temp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = temp.path();
    let vm = success(home, &["create", "Lab", "--disk-mib", "64"]);
    let id = vm["id"].as_str().unwrap();
    assert_eq!(vm["accel"], "native");
    assert_eq!(vm["cpus"], 2);
    assert_eq!(vm["memory_mib"], 1024);
    let res = invoke(home, &["run", id]);
    assert!(!res.status.success());
    let shown = success(home, &["show", id]);
    assert_eq!(shown["state"], "failed");
    let message = shown["last_error"].as_str().unwrap();
    assert!(!message.is_empty());
    assert!(String::from_utf8_lossy(&res.stderr).contains(message));
    assert!(home.join("machines").join(id).join("disk.raw").exists());
    success(home, &["delete", id, "--confirm", id]);
}
