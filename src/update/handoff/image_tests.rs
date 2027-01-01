use super::*;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn accept_only_the_digest_addressed_copy_of_the_verified_source() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("handoff-image-test-{}-{now}", std::process::id()));
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::create_dir(&root).unwrap();
    let entry = root.join("riverswarm-update.exe");
    fs::write(&entry, b"authenticated test fixture").unwrap();
    let cache = Cache::under(&root, true).unwrap();
    let expected = cache.named(&digest(&regular(&entry).unwrap()).unwrap());
    fs::copy(&entry, &expected).unwrap();
    assert!(compare_copy(&entry, &cache, &expected).is_ok());
    assert!(compare_copy(&entry, &cache, &entry).is_err());
    let elsewhere = cache.path.join("other.exe");
    fs::copy(&expected, &elsewhere).unwrap();
    assert!(compare_copy(&entry, &cache, &elsewhere).is_err());
    fs::write(&expected, b"changed fixture").unwrap();
    assert!(compare_copy(&entry, &cache, &expected).is_err());
    drop(cache);
    fs::remove_dir_all(root).unwrap();
}
