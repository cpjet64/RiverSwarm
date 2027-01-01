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
fn setup_catalog_hashes_the_lowercase_digest_without_bom_or_line_ending() {
    let raw = sha256(b"abc".as_slice()).unwrap();
    let record = b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let member = super::executable::hash_record_digest(&raw).unwrap();
    assert_eq!(member, sha256(record.as_slice()).unwrap());
    assert_ne!(member, raw);
    assert_ne!(
        member,
        sha256(record.to_ascii_uppercase().as_slice()).unwrap()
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
    assert!(super::pin_directory(&junction).is_err());
    assert!(super::verify_setup(&junction.join("setup.exe")).is_err());
    fs::remove_dir(&junction).unwrap();
    assert!(target.is_dir());
}

#[test]
fn directory_guard_pins_ancestors_while_children_can_be_created() {
    let scratch = Scratch::new();
    let parent = scratch.0.join("install");
    let child = parent.join("staged");
    fs::create_dir_all(&child).unwrap();
    let guard = super::pin_directory(&child).unwrap();
    let old = child.join("incoming");
    fs::write(&old, b"staged").unwrap();
    fs::rename(&old, child.join("payload")).unwrap();
    assert!(fs::rename(&child, parent.join("other")).is_err());
    assert!(fs::rename(&parent, scratch.0.join("moved")).is_err());
    assert!(super::pin_directory(&child.join("payload")).is_err());
    assert!(super::pin_directory(&child.join("..")).is_err());
    assert!(super::pin_directory(&parent.join("staged. ")).is_err());
    assert!(super::pin_directory(&parent.join("staged::$INDEX_ALLOCATION")).is_err());
    assert!(super::pin_directory(Path::new(r"\\server\share\target")).is_err());
    drop(guard);
    fs::rename(&parent, scratch.0.join("moved")).unwrap();
}

#[test]
fn setup_checks_reject_aliases_other_publishers_and_non_executables() {
    let scratch = Scratch::new();
    let image = scratch.0.join("setup.exe");
    let other = scratch.0.join("alias.exe");
    fs::copy(std::env::current_exe().unwrap(), &image).unwrap();
    let writer = OpenOptions::new().write(true).open(&image).unwrap();
    assert!(super::verify_setup(&image).is_err());
    drop(writer);
    fs::hard_link(&image, &other).unwrap();
    assert!(super::verify_setup(&other).is_err());
    fs::remove_file(&other).unwrap();
    assert!(super::verify_setup(&image).is_err()); // ordinary unsigned test executable
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    fs::copy(system.join("System32/where.exe"), &image).unwrap();
    assert!(super::verify_setup(&image).is_err()); // foreign Windows publisher
    fs::write(&image, include_bytes!("fixtures/windows-sha256-v2.cat")).unwrap();
    assert!(super::verify_setup(&image).is_err());
    assert!(super::verify_setup(&scratch.0.join("setup.exe:data.exe")).is_err());
    assert!(super::verify_setup(Path::new("setup.exe")).is_err());
}

#[test]
fn release_asset_names_require_the_versioned_setup_or_zip_and_exact_catalog_sibling() {
    let scratch = Scratch::new();
    let catalog = scratch.0.join("irrelevant.cat");
    for name in [
        "RiverSwarm-1.2.3-windows-x64.msi",
        "RiverSwarm-1.2-windows-x64-setup.exe",
        "RiverSwarm-1.2.3-windows-arm64-setup.exe",
        "RiverSwarm-1.2.3-windows-x64-setup.exe:part",
    ] {
        assert!(super::is_setup_release(name).is_err());
    }
    for (base, setup) in [
        ("RiverSwarm-1.2.3-rc.1+build.1-windows-x64.zip", false),
        ("RiverSwarm-1.2.3-rc.1+build.1-windows-x64-setup.exe", true),
    ] {
        assert_eq!(super::is_setup_release(base), Ok(setup));
        let image = scratch.0.join(base);
        assert!(super::verify_asset(&image, &catalog, base).is_err());
        let remote = scratch.0.join("elsewhere").join(format!("{base}.cat"));
        assert!(super::verify_asset(&image, &remote, base).is_err());
    }
}

#[test]
#[ignore = "requires RIVERSWARM_SIGNED_FIXTURE_ZIP with its signed sibling catalog"]
fn verified_candidate_images_and_copies_stay_locked_and_tampering_is_rejected() {
    use std::io::{Read, Seek, SeekFrom, Write, copy};

    let candidate = PathBuf::from(std::env::var_os("RIVERSWARM_SIGNED_FIXTURE_ZIP").unwrap());
    let name = candidate.file_name().unwrap().to_str().unwrap();
    let cat = candidate.with_file_name(format!("{name}.cat"));
    let zip = super::verify_asset(&candidate, &cat, name).expect("authenticate the candidate ZIP");
    assert_eq!(
        zip.sha256(),
        &sha256(File::open(&candidate).unwrap()).unwrap()
    );
    let mut archive = zip::ZipArchive::new(File::open(&candidate).unwrap()).unwrap();
    let scratch = Scratch::new();
    let image = scratch.0.join("source.exe");
    let copied = scratch.0.join("copy.exe");
    let mut member = archive.by_name("riverswarm-desktop.exe").unwrap();
    copy(&mut member, &mut File::create(&image).unwrap()).unwrap();
    let source = super::verify_setup(&image).expect("authenticate the signed PE");
    assert!(OpenOptions::new().write(true).open(&image).is_err());
    assert!(fs::rename(&image, &copied).is_err());
    fs::copy(&image, &copied).unwrap();
    let copy = super::verify_setup(&copied).expect("authenticate the copied PE");
    assert_eq!(source.sha256(), copy.sha256());
    drop(copy);
    let mut writer = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&copied)
        .unwrap();
    let mut byte = [0];
    writer.seek(SeekFrom::Start(0x40)).unwrap();
    writer.read_exact(&mut byte).unwrap();
    writer.seek(SeekFrom::Start(0x40)).unwrap();
    writer.write_all(&[byte[0] ^ 1]).unwrap();
    drop(writer);
    assert!(super::verify_setup(&copied).is_err());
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
