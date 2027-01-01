use super::*;

struct Fixture {
    root: PathBuf,
    entry: PathBuf,
}

impl Fixture {
    fn create() -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("handoff-tests");
        fs::create_dir_all(&parent).unwrap();
        let root = parent.join(hex_id().unwrap());
        fs::create_dir(&root).unwrap();
        let entry = root.join("riverswarm-update.exe");
        fs::write(&entry, b"first signed image fixture").unwrap();
        Self { root, entry }
    }

    fn cache(&self) -> Cache {
        Cache::under(&self.root, true).unwrap()
    }

    fn stage(&self) -> StagedHelper {
        stage_in(&self.entry, self.cache()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The unique directory and all files below it were created by this fixture.
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn staged_image_is_independent_and_immutable_through_launch() {
    let fixture = Fixture::create();
    let guard = fixture.stage();
    assert_ne!(guard.path(), &fixture.entry);
    assert_eq!(
        fs::read(guard.path()).unwrap(),
        fs::read(&fixture.entry).unwrap()
    );
    assert!(fs::write(guard.path(), b"modified").is_err());
    assert!(fs::remove_file(guard.path()).is_err());
    fs::write(&fixture.entry, b"next image").unwrap();
    assert_eq!(
        fs::read(guard.path()).unwrap(),
        b"first signed image fixture"
    );
}

#[test]
fn reuse_a_verified_copy_and_preserve_active_and_unrelated_files() {
    let fixture = Fixture::create();
    let first = fixture.stage();
    let path = first.path().to_owned();
    assert_eq!(fixture.stage().path(), &path);
    let user_file = path.parent().unwrap().join("notes.txt");
    fs::write(&user_file, b"user notes").unwrap();
    fs::write(&fixture.entry, b"next image").unwrap();
    let next = fixture.stage();
    assert_ne!(next.path(), path);
    assert!(path.exists());
    drop(first);
    drop(next);
    let _next = fixture.stage();
    assert!(!path.exists());
    assert_eq!(fs::read(user_file).unwrap(), b"user notes");
}

#[test]
fn mismatched_image_in_cache_cannot_be_launched() {
    let fixture = Fixture::create();
    let path = fixture.stage().path().to_owned();
    fs::write(&path, b"different data").unwrap();
    assert!(stage_in(&fixture.entry, fixture.cache()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"different data");
}

#[test]
fn refuse_empty_and_nonregular_sources() {
    let fixture = Fixture::create();
    fs::write(&fixture.entry, b"").unwrap();
    assert!(stage_in(&fixture.entry, fixture.cache()).is_err());
    assert!(stage_in(&fixture.root, fixture.cache()).is_err());
}
