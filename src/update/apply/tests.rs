use super::{FILES, JOURNAL, Kind, Package, WORK, file_sha256, fsops, transaction};
use std::{
    fs::{self, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::current_dir().unwrap().join(".ci-cache");
        fs::create_dir_all(&base).unwrap();
        let root = fsops::with_unique_name(&base, "portable-transaction-test").unwrap();
        fsops::private_dir(&root).unwrap();
        Self { root }
    }

    fn ready(&self) -> (Package, Package) {
        let working = self.root.join(WORK);
        fsops::private_dir(&working).unwrap();
        for (folder, version) in [
            (&self.root, "1.0.0"),
            (&working.join("old"), "1.0.0"),
            (&working.join("new"), "2.0.0"),
        ] {
            fs::create_dir_all(folder.join("updater")).unwrap();
            for path in FILES {
                fs::write(folder.join(path), format!("{version} {path}")).unwrap();
            }
        }
        let old = fixture_verify(&self.root, Some("1.0.0")).unwrap();
        let new = fixture_verify(&working.join("new"), Some("2.0.0")).unwrap();
        fsops::write_new(&working.join("intent"), &transaction::identity(&old, &new)).unwrap();
        (old, new)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Everything in this unique fixture is created by this test process.
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("portable-transaction-test-")
        );
        fs::remove_dir_all(&self.root).unwrap();
    }
}

// Only the signing boundary is substituted here. All file operations use the production routines.
fn fixture_verify(root: &Path, expected: Option<&str>) -> Result<Package, String> {
    let metadata = fs::read_to_string(root.join(FILES[3])).map_err(|e| e.to_string())?;
    let (version, _) = metadata.split_once(' ').ok_or("bad fixture")?;
    if expected.is_some_and(|value| value != version) {
        return Err("wrong version".into());
    }
    let hashes = FILES
        .iter()
        .map(|name| file_sha256(&root.join(name)))
        .collect::<Result<_, _>>()?;
    for file in FILES {
        if fs::read(root.join(file)).map_err(|e| e.to_string())?
            != format!("{version} {file}").as_bytes()
        {
            return Err("fixture integrity mismatch".into());
        }
    }
    Ok(Package {
        kind: Kind::Portable,
        version: version.to_owned(),
        hashes,
    })
}

#[test]
fn portable_updates_all_files_and_preserves_local_state() {
    let f = Fixture::new();
    let (old, new) = f.ready();
    for dir in ["cuda", "d3dlayers", "saved-vms"] {
        fs::create_dir(f.root.join(dir)).unwrap();
        fs::write(f.root.join(dir).join("local.dat"), b"keep").unwrap();
    }
    transaction::apply_staged(&f.root, &old, &new, fixture_verify).unwrap();
    assert_eq!(fixture_verify(&f.root, None).unwrap().hashes, new.hashes);
    for dir in ["cuda", "d3dlayers", "saved-vms"] {
        assert_eq!(
            fs::read(f.root.join(dir).join("local.dat")).unwrap(),
            b"keep"
        );
    }
    assert!(!f.root.join(JOURNAL).exists());
    assert!(!f.root.join(WORK).exists());
    transaction::recover(&f.root, fixture_verify).unwrap();
}

#[test]
fn locked_late_file_rolls_back_earlier_replacements_and_retries() {
    let f = Fixture::new();
    let (old, new) = f.ready();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(f.root.join(FILES[4]))
        .unwrap();
    let error = transaction::apply_staged(&f.root, &old, &new, fixture_verify).unwrap_err();
    assert!(error.contains("rolled back"), "{error}");
    assert_eq!(fixture_verify(&f.root, None).unwrap().hashes, old.hashes);
    drop(held);
    let (old, new) = f.ready();
    transaction::apply_staged(&f.root, &old, &new, fixture_verify).unwrap();
    assert_eq!(fixture_verify(&f.root, None).unwrap().hashes, new.hashes);
}

#[test]
fn restore_recognizes_partial_or_committed_transaction_after_restart() {
    for committed in [false, true] {
        let f = Fixture::new();
        let (old, new) = f.ready();
        let work = f.root.join(WORK);
        fsops::rename_new(&work.join("intent"), &f.root.join(JOURNAL)).unwrap();
        fs::copy(work.join("new").join(FILES[0]), f.root.join(FILES[0])).unwrap();
        if committed {
            fsops::write_new(&work.join("committed"), &transaction::identity(&old, &new)).unwrap();
        }
        transaction::recover(&f.root, fixture_verify).unwrap();
        let target = if committed { new } else { old };
        assert_eq!(fixture_verify(&f.root, None).unwrap().hashes, target.hashes);
    }
}

#[test]
fn retained_journal_does_not_authorize_unowned_data() {
    let f = Fixture::new();
    let (old, new) = f.ready();
    let work = f.root.join(WORK);
    fsops::rename_new(&work.join("intent"), &f.root.join(JOURNAL)).unwrap();
    fs::write(f.root.join(JOURNAL), "../elsewhere").unwrap();
    assert!(transaction::recover(&f.root, fixture_verify).is_err());
    assert_eq!(fixture_verify(&f.root, None).unwrap().hashes, old.hashes);
    assert!(work.is_dir());
    fs::write(f.root.join(JOURNAL), transaction::identity(&old, &new)).unwrap();
    fs::write(f.root.join(FILES[4]), "user content").unwrap();
    assert!(transaction::recover(&f.root, fixture_verify).is_err());
    assert_eq!(fs::read(f.root.join(FILES[4])).unwrap(), b"user content");
    assert_eq!(
        fs::read(f.root.join(FILES[0])).unwrap(),
        b"1.0.0 riverswarm.exe"
    );
}

#[test]
fn live_session_blocks_update_lock() {
    let f = Fixture::new();
    let gate = f.root.join(".riverswarm-session.lock");
    let shared = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(3)
        .open(gate)
        .unwrap();
    assert!(fsops::package_lock(&f.root).is_err());
    drop(shared);
    let exclusive = fsops::package_lock(&f.root).unwrap();
    assert!(fsops::package_lock(&f.root).is_err());
    drop(exclusive);
}
#[test]
fn restarted_worker_recovers_after_process_exit_mid_swap() {
    use std::os::windows::process::CommandExt;
    const CHILD: &str = "RIVERSWARM_TEST_CRASH_TRANSACTION";
    if let Some(path) = std::env::var_os(CHILD) {
        let root = PathBuf::from(path);
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("portable-transaction-test-")
        );
        let work = root.join(WORK);
        let next = work.join("slot-0.next");
        fsops::rename_new(&work.join("intent"), &root.join(JOURNAL)).unwrap();
        fsops::copy_new(&work.join("new").join(FILES[0]), &next).unwrap();
        fsops::replace(&root.join(FILES[0]), &next, &work.join("slot-0.previous")).unwrap();
        std::process::exit(37);
    }

    let f = Fixture::new();
    let (old, _) = f.ready();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(std::thread::current().name().unwrap())
        .env(CHILD, &f.root)
        .creation_flags(0x08000000)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(37));
    assert!(f.root.join(JOURNAL).is_file());
    assert_ne!(file_sha256(&f.root.join(FILES[0])).unwrap(), old.hashes[0]);
    transaction::recover(&f.root, fixture_verify).unwrap();
    assert_eq!(fixture_verify(&f.root, None).unwrap().hashes, old.hashes);
}
