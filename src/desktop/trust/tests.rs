use std::{
    fs::{self, File, OpenOptions},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

use super::{
    digest::sha256,
    locks::HeldFiles,
    manifest::{PAYLOAD, inventory},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let exe = std::env::current_exe().unwrap();
        let parent = exe.parent().unwrap();
        loop {
            let root = parent.join(format!(
                "trust-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => return Self(root),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("create isolated trust test directory: {e}"),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove scoped verifier fixture");
    }
}

fn sample_inventory() -> Value {
    let files = PAYLOAD
        .iter()
        .map(|name| json!({"path": name,"sha256": "00".repeat(32)}))
        .collect::<Vec<_>>();
    json!({"format":1,"product":"RiverSwarm","project_id":337,"source_commit":"a".repeat(40),"kind":"portable","arch":"x64","version":"1.2.3","files":files})
}

fn parse(value: &Value) -> Result<usize, String> {
    inventory(&serde_json::to_vec(value).unwrap(), Some("1.2.3")).map(|pkg| pkg.files.len())
}

#[test]
fn requires_a_matching_complete_package_before_updater_use() {
    let valid = sample_inventory();
    assert_eq!(parse(&valid).unwrap(), PAYLOAD.len());
    for (field, wrong) in [
        ("product", "another tool"),
        ("version", "1.0.0"),
        ("kind", "other"),
        ("arch", "x86"),
    ] {
        let mut value = valid.clone();
        value[field] = json!(wrong);
        assert!(parse(&value).is_err(), "accepted invalid {field}");
    }
    let mut wrong_project = valid.clone();
    wrong_project["project_id"] = json!(338);
    assert!(parse(&wrong_project).is_err());
    let mut unknown_commit = valid.clone();
    unknown_commit["source_commit"] = json!("unknown");
    assert!(parse(&unknown_commit).is_err());
    let mut missing = valid;
    missing["files"].as_array_mut().unwrap().pop();
    assert!(parse(&missing).is_err());
}

#[test]
fn rejects_ambiguous_image_names_and_invalid_hashes() {
    for path in [
        "updater/riverswarm-update.exe",
        "updater/RIVERSWARM-UPDATE.EXE",
    ] {
        let mut value = sample_inventory();
        value["files"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":path,"sha256":"00".repeat(32)}));
        assert!(parse(&value).is_err());
    }
    let mut value = sample_inventory();
    value["files"][0]["sha256"] = json!("xy".repeat(32));
    assert!(parse(&value).is_err());
    value["files"][0]["path"] = json!("../riverswarm.exe");
    assert!(parse(&value).is_err());
}

#[test]
fn hashes_exact_bytes_and_checks_the_digest_against_a_known_result() {
    let hex = sha256(b"abc".as_slice())
        .unwrap()
        .map(|b| format!("{b:02x}"))
        .concat();
    assert_eq!(
        hex,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_ne!(
        sha256(b"abc".as_slice()).unwrap(),
        sha256(b"abc\n".as_slice()).unwrap()
    );
}

#[test]
fn held_images_deny_write_and_rename_until_the_guard_is_released() {
    let temp = Scratch::new();
    let package = temp.0.join("portable");
    fs::create_dir(&package).unwrap();
    let image = package.join("riverswarm-update.exe");
    fs::write(&image, b"original").unwrap();
    let mut held = HeldFiles::lock_root(&package).unwrap();
    assert_eq!(held.hold_file(&image, 8).unwrap(), b"original");
    assert!(OpenOptions::new().write(true).open(&image).is_err());
    assert!(fs::rename(&image, package.join("moved.exe")).is_err());
    assert!(fs::rename(&package, temp.0.join("moved")).is_err());
    drop(held);
    fs::write(&image, b"different").unwrap();
    fs::rename(&package, temp.0.join("moved")).unwrap();
}

#[test]
fn rejects_link_aliases_large_files_and_preexisting_writers() {
    let temp = Scratch::new();
    let mut held = HeldFiles::lock_root(&temp.0).unwrap();
    let path = temp.0.join("sample");
    fs::write(&path, b"abcd").unwrap();
    assert!(held.hold_file(&path, 3).is_err());
    let writer = OpenOptions::new().write(true).open(&path).unwrap();
    assert!(held.hold_file(&path, 4).is_err());
    drop(writer);
    fs::hard_link(&path, temp.0.join("alias")).unwrap();
    assert!(held.hold_file(&path, 4).is_err());
    assert!(held.hold_file(&temp.0.join("alias"), 4).is_err());
}

#[test]
fn rejects_junctions_in_the_walk_to_the_package() {
    let temp = Scratch::new();
    let target = temp.0.join("target");
    let junction = temp.0.join("junction");
    fs::create_dir(&target).unwrap();
    let system = Path::new(&std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let status = Command::new(system)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:RS_TEST_JUNCTION -Target $env:RS_TEST_TARGET | Out-Null"])
        .env("RS_TEST_JUNCTION", &junction).env("RS_TEST_TARGET", &target)
        .creation_flags(0x08000000).stdin(Stdio::null()).stdout(Stdio::null()).status().unwrap();
    assert!(status.success());
    assert!(HeldFiles::lock_root(&junction).is_err());
    fs::remove_dir(&junction).unwrap();
    assert!(target.is_dir());
}

#[test]
fn incomplete_package_never_produces_an_executable_entry() {
    let temp = Scratch::new();
    fs::create_dir(temp.0.join("updater")).unwrap();
    fs::write(
        temp.0.join("riverswarm-package.json"),
        sample_inventory().to_string(),
    )
    .unwrap();
    File::create(temp.0.join("riverswarm-package.cat")).unwrap();
    assert!(super::verify(&temp.0).is_err());
    assert!(super::verify_recovery(&temp.0).is_err());
}

#[test]
fn holds_every_bootstrap_dependency_and_rejects_changed_bytes() {
    let temp = Scratch::new();
    fs::create_dir(temp.0.join("updater")).unwrap();
    for name in PAYLOAD {
        let data = name.as_bytes();
        fs::write(temp.0.join(name), data).unwrap();
    }
    {
        let mut held = HeldFiles::lock_root(&temp.0).unwrap();
        for name in PAYLOAD {
            super::hold_matching_file(
                &mut held,
                &temp.0.join(name),
                &sha256(name.as_bytes()).unwrap(),
            )
            .unwrap();
            assert!(fs::write(temp.0.join(name), b"changed").is_err());
        }
    }
    for name in PAYLOAD {
        fs::write(temp.0.join(name), b"changed").unwrap();
        let mut held = HeldFiles::lock_root(&temp.0).unwrap();
        assert!(
            super::hold_matching_file(
                &mut held,
                &temp.0.join(name),
                &sha256(name.as_bytes()).unwrap()
            )
            .is_err()
        );
        drop(held);
        fs::write(temp.0.join(name), name.as_bytes()).unwrap();
    }
}
