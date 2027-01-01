use super::{Downloads, cache};

#[path = "signed_pair.rs"]
mod signed_pair;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

const NAME: &str = "RiverSwarm-0.2.0-windows-x64-setup.exe";

struct TestRoot(PathBuf);
impl TestRoot {
    fn new() -> Self {
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(".ci-cache");
        fs::create_dir_all(&base).unwrap();
        let path = base.join(format!(
            "update-cache-test-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn abandoned(root: &Path) -> PathBuf {
    // Deliberately only release the Win32 handles, as if the process was killed.
    let cache = cache::Cache::acquire(root).unwrap();
    let (path, _held, mut receipt) = cache.create_stage().unwrap();
    for name in [NAME.to_string(), format!("{NAME}.cat")] {
        let mut file = cache::begin(&mut receipt, &path, &name).unwrap();
        file.write_all(b"partial download").unwrap();
    }
    path
}

#[test]
fn next_attempt_reclaims_recorded_files_and_refuses_a_concurrent_transfer() {
    let root = TestRoot::new();
    let old = abandoned(&root.0);
    assert!(old.join(NAME).is_file());
    let active = Downloads::at(&root.0).unwrap();
    assert!(!old.exists());
    assert!(Downloads::at(&root.0).is_err());
    let path = active.directory.clone();
    assert!(path.is_dir());
    drop(active);
    assert!(!path.exists());
    drop(Downloads::at(&root.0).unwrap());
}

#[test]
fn replacement_file_and_hard_link_remain_untouched() {
    let root = TestRoot::new();
    let old = abandoned(&root.0);
    fs::rename(old.join(NAME), old.join("original")).unwrap();
    fs::write(old.join(NAME), b"unrelated").unwrap();
    let hard = abandoned(&root.0);
    fs::hard_link(hard.join(NAME), root.0.join("independent-link")).unwrap();
    drop(Downloads::at(&root.0).unwrap());
    assert_eq!(fs::read(old.join(NAME)).unwrap(), b"unrelated");
    assert_eq!(fs::read(old.join("original")).unwrap(), b"partial download");
    assert_eq!(fs::read(hard.join(NAME)).unwrap(), b"partial download");
    assert_eq!(
        fs::read(root.0.join("independent-link")).unwrap(),
        b"partial download"
    );
}

#[test]
fn foreign_cache_marker_and_unrecorded_files_are_preserved() {
    let root = TestRoot::new();
    let cache = root.0.join("RiverSwarm").join("UpdateDownloads");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("lease-v1"), b"owned elsewhere").unwrap();
    assert!(Downloads::at(&root.0).is_err());
    assert_eq!(
        fs::read(cache.join("lease-v1")).unwrap(),
        b"owned elsewhere"
    );
    let another = TestRoot::new();
    let old = abandoned(&another.0);
    fs::write(old.join("unrelated.bin"), b"keep").unwrap();
    drop(Downloads::at(&another.0).unwrap());
    assert_eq!(fs::read(old.join("unrelated.bin")).unwrap(), b"keep");
    assert!(!old.join(NAME).exists());
}

#[test]
fn interrupted_empty_cache_initialization_is_recoverable() {
    for prefix in [None, Some("RiverSwarm Windows")] {
        let root = TestRoot::new();
        let base = root.0.join("RiverSwarm/UpdateDownloads");
        fs::create_dir_all(&base).unwrap();
        if let Some(prefix) = prefix {
            fs::write(base.join("lease-v1"), prefix).unwrap();
        }
        drop(Downloads::at(&root.0).unwrap());
        assert!(
            fs::read_to_string(base.join("lease-v1"))
                .unwrap()
                .ends_with("downloads v1\n")
        );
    }
}
