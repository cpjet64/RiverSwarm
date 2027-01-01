use super::{Candidate, Downloads, VerifiedDownload, ZIP};
use crate::update::{
    apply::{self, Target},
    file_sha256,
};
use riverswarm::update_trust::verify_package;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
use zip::ZipArchive;

// The release contract is independent of the updater's replacement order.
const PAYLOAD: [&str; 5] = [
    "riverswarm.exe",
    "riverswarm-desktop.exe",
    "updater/riverswarm-update.exe",
    "riverswarm-package.json",
    "riverswarm-package.cat",
];
const USER_FILES: [&str; 4] = [
    "cuda/runtime.bin",
    "d3dlayers/layer.bin",
    "state/guest.disk",
    "operator-notes.txt",
];
type Hashes = BTreeMap<&'static str, String>;

fn inspect(root: &Path, version: &str) -> Hashes {
    let verified = verify_package(root, Some(version)).unwrap();
    assert_eq!(verified.manifest().kind, "portable");
    assert_eq!(verified.manifest().files.len(), 3);
    assert_eq!(
        Target::identify(root, "portable", version),
        Ok(Target::Portable)
    );
    PAYLOAD
        .map(|name| (name, file_sha256(&root.join(name)).unwrap()))
        .into()
}

fn extract_reference(candidate: &Candidate, root: &Path) -> Hashes {
    // Independently seed the old installation and the expected result using
    // exact release members. Never interpret archive names as output paths.
    let (zip, _locked) = candidate.verified(ZIP).unwrap();
    let mut archive = ZipArchive::new(File::open(zip).unwrap()).unwrap();
    fs::create_dir(root).unwrap();
    fs::create_dir(root.join("updater")).unwrap();
    for name in PAYLOAD {
        let mut member = archive.by_name(name).unwrap();
        let size = member.size();
        assert!((1..=1024 * 1024 * 1024).contains(&size));
        let mut file = File::create_new(root.join(name)).unwrap();
        let bytes = io::copy(&mut std::io::Read::take(&mut member, size + 1), &mut file).unwrap();
        assert_eq!(bytes, size);
    }
    inspect(root, candidate.version)
}

fn sentinel(name: &str) -> Vec<u8> {
    format!("Operator-owned preview fixture\0{name}\r\n").into_bytes()
}

fn seed_user_state(root: &Path) {
    for name in USER_FILES {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, sentinel(name)).unwrap();
    }
}

fn assert_user_state(root: &Path) {
    for name in USER_FILES {
        assert_eq!(
            fs::read(root.join(name)).unwrap(),
            sentinel(name),
            "{name} changed"
        );
    }
}

fn clean_state(root: &Path, version: &str, expected: &Hashes) {
    assert_eq!(&inspect(root, version), expected);
    assert_user_state(root);
    assert!(!root.join(".riverswarm-update-journal.json").exists());
    assert!(!root.join(".riverswarm-transaction").exists());
}

fn copy_payload(source: &Path, target: &Path) {
    fs::create_dir(target).unwrap();
    fs::create_dir(target.join("updater")).unwrap();
    for name in PAYLOAD {
        fs::copy(source.join(name), target.join(name)).unwrap();
    }
}

fn busy_and_rollback(
    root: &Path,
    asset: &VerifiedDownload<'_>,
    old: &Candidate,
    new: &Candidate,
    original: &Hashes,
) {
    let install = || apply::install(root, Target::Portable, asset, old.version, new.version);
    let session = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(3)
        .open(root.join(".riverswarm-session.lock"))
        .unwrap();
    let error = install().unwrap_err();
    assert!(
        error.contains("update lock unavailable"),
        "unexpected busy result: {error}"
    );
    drop(session);
    clean_state(root, old.version, original);

    // Permit verification/backup reads but deny replacement of the last PE.
    let desktop = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(root.join("riverswarm-desktop.exe"))
        .unwrap();
    let error = install().unwrap_err();
    assert!(
        error.contains("Update rolled back:"),
        "late-file conflict did not roll back: {error}"
    );
    drop(desktop);
    clean_state(root, old.version, original);
}

fn recover_mixed_tree(
    root: &Path,
    new_payload: &Path,
    old: &Hashes,
    new: &Hashes,
    old_version: &str,
    new_version: &str,
) {
    // Model the persistent state immediately after a worker replaced the first
    // PE and then exited. Both staged payloads and their manifests are genuine.
    let txn = root.join(".riverswarm-transaction");
    fs::create_dir(&txn).unwrap();
    copy_payload(root, &txn.join("old"));
    copy_payload(new_payload, &txn.join("new"));
    let record = format!(
        r#"{{"format":1,"old":"{}","new":"{}"}}"#,
        old["riverswarm-package.json"], new["riverswarm-package.json"]
    );
    fs::write(root.join(".riverswarm-update-journal.json"), record).unwrap();
    fs::copy(
        new_payload.join("riverswarm.exe"),
        root.join("riverswarm.exe"),
    )
    .unwrap();
    assert_eq!(
        file_sha256(&root.join("riverswarm.exe")).unwrap(),
        new["riverswarm.exe"]
    );
    assert!(
        verify_package(root, Some(old_version)).is_err(),
        "fixture must contain mixed bytes"
    );
    apply::recover(root, new_version).unwrap();
    clean_state(root, old_version, old);
}

pub(super) fn exercise(old: &Candidate, new: &Candidate, scratch: &Path) {
    let root = scratch.join("portable-live");
    let reference = scratch.join("portable-expected");
    let before = extract_reference(old, &root);
    let after = extract_reference(new, &reference);
    for name in [
        "riverswarm.exe",
        "riverswarm-desktop.exe",
        "updater/riverswarm-update.exe",
    ] {
        assert_ne!(
            before[name], after[name],
            "expected two distinct release binaries for {name}"
        );
    }
    seed_user_state(&root);
    let mut downloads = Downloads::at(scratch).unwrap();
    let signed = new.stage_portable(&mut downloads);
    busy_and_rollback(&root, &signed, old, new, &before);
    recover_mixed_tree(&root, &reference, &before, &after, old.version, new.version);
    apply::install(&root, Target::Portable, &signed, old.version, new.version).unwrap();
    clean_state(&root, new.version, &after);
    assert!(apply::install(&root, Target::Portable, &signed, new.version, old.version).is_err());
    clean_state(&root, new.version, &after);
}
