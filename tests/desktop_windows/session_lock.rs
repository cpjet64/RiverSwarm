use super::open_lock;
use std::{fs, path::PathBuf};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn only_portable_first_launch_creates_the_lock() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("desktop-session-lock-{}", std::process::id()));
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::create_dir(&root).unwrap();
    let scratch = Scratch(root);
    let lock = scratch.0.join(".riverswarm-session.lock");

    assert!(open_lock(&scratch.0, true).unwrap_err().contains("Setup"));
    assert!(!lock.exists());

    let reader = open_lock(&scratch.0, false).unwrap().unwrap();
    assert!(lock.is_file());
    assert!(open_lock(&scratch.0, true).unwrap().is_some());
    drop(reader);
}
