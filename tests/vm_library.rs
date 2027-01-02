use riverswarm::vm::{Acceleration, Config, Library, MIB, State, Vm};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
    thread,
};
use tempfile::TempDir;

fn scratch() -> TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

fn machine(name: &str) -> Config {
    Config {
        name: name.into(),
        cpus: 2,
        memory_mib: 384,
        disk_mib: 64,
        accel: Acceleration::Software,
    }
}

fn disk(root: &Path, vm: &Vm) -> PathBuf {
    root.join("machines").join(&vm.id).join("disk.raw")
}

fn create_one() -> (TempDir, Library, Vm, PathBuf) {
    let dir = scratch();
    let mut db = Library::open(dir.path()).unwrap();
    let vm = db.create(machine("guest")).unwrap();
    let path = disk(dir.path(), &vm);
    (dir, db, vm, path)
}

#[test]
fn two_independent_disks_and_settings_survive_database_reopen_and_selective_removal() {
    let (root, mut db, vm, file) = create_one();
    let second = db.create(machine("  東京 ../🦀  ")).unwrap();
    let other = disk(root.path(), &second);
    assert_eq!(second.name, "東京 ../🦀");
    assert_eq!(vm.state, State::Stopped);
    assert_eq!(vm.id.len(), 32);
    assert_ne!(vm.id, second.id);
    assert_eq!(fs::metadata(&file).unwrap().len(), 64 * MIB);
    let mut writer = OpenOptions::new().write(true).open(&other).unwrap();
    writer.seek(SeekFrom::End(-5)).unwrap();
    writer.write_all(b"carry").unwrap();
    writer.sync_all().unwrap();
    drop((writer, db));
    let mut db = Library::open(root.path()).unwrap();
    assert_eq!(db.get(&vm.id).unwrap(), vm);
    assert_eq!(db.get(&second.id).unwrap(), second);
    assert_eq!(db.list().unwrap().len(), 2);
    let tail = |path: &Path| {
        let mut input = File::open(path).unwrap();
        input.seek(SeekFrom::End(-5)).unwrap();
        let mut bytes = [0u8; 5];
        input.read_exact(&mut bytes).unwrap();
        bytes
    };
    assert_eq!(tail(&file), [0; 5]);
    db.delete(&vm.id).unwrap();
    assert!(!file.parent().unwrap().exists());
    assert_eq!(tail(&other), *b"carry");
    assert_eq!(db.list().unwrap(), vec![second]);
    assert!(db.delete(&vm.id).is_err());
}

#[test]
fn creating_the_same_name_concurrently_yields_only_one_disk() {
    let root = scratch();
    let gate = Arc::new(Barrier::new(2));
    let mut workers = Vec::new();
    for name in ["Guest", " guest "] {
        let mut db = Library::open(root.path()).unwrap();
        let ready = gate.clone();
        workers.push(thread::spawn(move || {
            ready.wait();
            db.create(machine(name))
        }));
    }
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|x| x.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .any(|x| x.as_ref().is_err_and(|s| s.contains("name")))
    );
    assert_eq!(root.path().join("machines").read_dir().unwrap().count(), 1);
}

#[test]
fn concurrent_library_reads_tolerate_committing_sqlite_journals() {
    let (root, db, vm, _file) = create_one();
    drop(db);
    let path = root.path().join("library.sqlite3");
    let gate = Arc::new(Barrier::new(2));
    let ready = gate.clone();
    let writer = thread::spawn(move || {
        let conn = rusqlite::Connection::open(path).unwrap();
        ready.wait();
        for i in 0..80 {
            conn.execute("UPDATE machines SET last_error=?1", [i.to_string()])
                .unwrap();
        }
    });
    gate.wait();
    for _ in 0..80 {
        let open = Library::open(root.path()).unwrap();
        assert_eq!(open.get(&vm.id).unwrap().state, State::Stopped);
    }
    writer.join().unwrap();
    let db = Library::open(root.path()).unwrap();
    assert_eq!(db.get(&vm.id).unwrap().last_error.as_deref(), Some("79"));
}

#[test]
fn database_and_sidecar_aliases_are_refused_without_modifying_the_original() {
    for suffix in ["", "-journal", "-shm", "-wal"] {
        let dir = scratch();
        let original = dir.path().join("unrelated");
        fs::write(&original, b"leave intact").unwrap();
        let file = dir.path().join(format!("library.sqlite3{suffix}"));
        fs::hard_link(&original, &file).unwrap();
        assert!(Library::open(dir.path()).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"leave intact");
        assert_eq!(fs::read(&file).unwrap(), b"leave intact");
    }
}

#[test]
fn invalid_id_cannot_traverse_and_unknown_contents_are_preserved() {
    let (dir, mut db, vm, file) = create_one();
    for id in ["../", ".", "A", &"A".repeat(32), &"0".repeat(32), &vm.name] {
        assert!(db.get(id).is_err());
        assert!(db.stop(id, true).is_err());
        assert!(db.delete(id).is_err());
    }
    let user = file.with_file_name("data.txt");
    fs::write(&user, b"unrelated").unwrap();
    assert!(db.delete(&vm.id).is_err());
    assert_eq!(fs::read(&user).unwrap(), b"unrelated");
    assert!(file.exists());
    assert_eq!(db.list().unwrap(), vec![vm]);
    assert!(dir.path().join("library.sqlite3").is_file());
}

#[test]
fn matching_size_does_not_authorize_removal_of_a_replacement_disk() {
    let (dir, mut db, vm, file) = create_one();
    let original = dir.path().join("moved");
    fs::rename(&file, &original).unwrap();
    File::create_new(&file).unwrap().set_len(64 * MIB).unwrap();
    assert!(db.delete(&vm.id).unwrap_err().contains("identity"));
    assert!(original.is_file());
    assert!(file.is_file());
    assert_eq!(db.get(&vm.id).unwrap(), vm);
}

#[test]
fn linked_or_truncated_disks_are_never_reformatted_or_removed() {
    let (dir, mut db, vm, file) = create_one();
    let alias = dir.path().join("alias");
    fs::hard_link(&file, &alias).unwrap();
    assert!(db.delete(&vm.id).is_err());
    assert!(file.exists() && alias.exists());
    fs::remove_file(&alias).unwrap();
    fs::write(&file, b"truncated").unwrap();
    assert!(db.delete(&vm.id).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"truncated");
    assert!(db.get(&vm.id).is_ok());
}

#[test]
fn lease_protects_even_a_stopped_record_and_lost_supervisors_are_reported() {
    let (root, mut db, vm, file) = create_one();
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .open(file.with_file_name("owner"))
        .unwrap();
    lease.try_lock().unwrap();
    assert!(db.delete(&vm.id).is_err());
    let conn = rusqlite::Connection::open(root.path().join("library.sqlite3")).unwrap();
    conn.execute("UPDATE machines SET state='running'", [])
        .unwrap();
    assert_eq!(db.get(&vm.id).unwrap().state, State::Running);
    db.stop(&vm.id, true).unwrap();
    db.stop(&vm.id, false).unwrap();
    assert_eq!(db.get(&vm.id).unwrap().state, State::Stopping);
    assert_eq!(
        conn.query_row("SELECT stop FROM machines", [], |r| r.get::<_, u8>(0))
            .unwrap(),
        2
    );
    assert!(db.delete(&vm.id).is_err());
    drop(lease);
    let recovered = Library::open(root.path()).unwrap().get(&vm.id).unwrap();
    assert_eq!(recovered.state, State::Failed);
    assert!(recovered.last_error.unwrap().contains("unexpectedly"));
    assert!(file.is_file());
    assert!(db.stop(&vm.id, false).is_err());
    db.delete(&vm.id).unwrap();
}

#[test]
fn a_copied_owner_cannot_replace_a_live_lease_or_authorize_deletion() {
    let (root, mut db, vm, file) = create_one();
    let owner = file.with_file_name("owner");
    let original = root.path().join("original-owner");
    let bytes = fs::read(&owner).unwrap();
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&owner)
        .unwrap();
    lease.try_lock().unwrap();
    let conn = rusqlite::Connection::open(root.path().join("library.sqlite3")).unwrap();
    conn.execute("UPDATE machines SET state='running'", [])
        .unwrap();
    fs::rename(&owner, &original).unwrap();
    fs::write(&owner, &bytes).unwrap();
    assert!(db.get(&vm.id).is_err());
    assert!(db.delete(&vm.id).is_err());
    assert!(file.is_file());
    assert_eq!(fs::read(&owner).unwrap(), bytes);
    fs::remove_file(&owner).unwrap();
    fs::rename(&original, &owner).unwrap();
    assert_eq!(db.get(&vm.id).unwrap().state, State::Running);
    drop(lease);
    db.delete(&vm.id).unwrap();
}

#[test]
fn interrupted_removal_can_only_resume_with_the_original_disk() {
    let (_root, mut db, vm, file) = create_one();
    let staged = file.with_file_name("removing.raw");
    fs::rename(&file, &staged).unwrap();
    let extra = file.with_file_name("hold");
    fs::write(&extra, b"keep").unwrap();
    assert!(db.delete(&vm.id).is_err());
    assert!(file.is_file());
    assert!(!staged.exists());
    assert_eq!(fs::read(&extra).unwrap(), b"keep");
}

#[test]
fn unrelated_and_incompatible_libraries_are_left_intact() {
    assert!(Library::open(Path::new("relative")).is_err());
    for ddl in [
        "CREATE TABLE other(data TEXT)",
        "PRAGMA application_id=0x5253564d; PRAGMA user_version=1",
        "PRAGMA application_id=0x5253564d; PRAGMA user_version=3",
    ] {
        let dir = scratch();
        let path = dir.path().join("library.sqlite3");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(ddl).unwrap();
        drop(conn);
        let before = fs::read(&path).unwrap();
        assert!(Library::open(dir.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[cfg(unix)]
#[test]
fn redirected_directory_never_donates_its_files() {
    let root = scratch();
    let external = scratch();
    std::os::unix::fs::symlink(external.path(), root.path().join("machines")).unwrap();
    assert!(Library::open(root.path()).is_err());
    assert_eq!(external.path().read_dir().unwrap().count(), 0);
}

#[test]
fn committed_removal_retries_after_each_interruption_without_silent_deletion() {
    for stage in 0..=3 {
        let (dir, db, vm, file) = create_one();
        drop(db);
        fs::rename(&file, file.with_file_name("removing.raw")).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("library.sqlite3")).unwrap();
        conn.execute("UPDATE machines SET removing=1,state='failed'", [])
            .unwrap();
        drop(conn);
        if stage > 0 {
            fs::remove_file(file.with_file_name("removing.raw")).unwrap();
        }
        if stage > 1 {
            fs::remove_file(file.with_file_name("owner")).unwrap();
        }
        if stage > 2 {
            fs::remove_dir(file.parent().unwrap()).unwrap();
        }
        let mut db = Library::open(dir.path()).unwrap();
        assert_eq!(db.get(&vm.id).unwrap().state, State::Failed);
        assert_eq!(file.with_file_name("removing.raw").exists(), stage == 0);
        db.delete(&vm.id).unwrap();
        assert!(!file.parent().unwrap().exists());
        assert!(db.list().unwrap().is_empty());
    }
}

#[test]
fn restore_into_a_new_owned_disk_keeps_file_identity_and_contents() {
    let (dir, mut db, vm, file) = create_one();
    let mut writer = OpenOptions::new().write(true).open(&file).unwrap();
    writer.seek(SeekFrom::Start(1024)).unwrap();
    writer.write_all(b"backed up").unwrap();
    writer.sync_all().unwrap();
    drop(writer);
    let copy = db.create(machine("Restored")).unwrap();
    let new_disk = disk(dir.path(), &copy);
    let mut target = OpenOptions::new().write(true).open(&new_disk).unwrap();
    let mut src = File::open(&file).unwrap();
    assert_eq!(std::io::copy(&mut src, &mut target).unwrap(), 64 * MIB);
    target.sync_all().unwrap();
    drop((src, target, db));
    let mut db = Library::open(dir.path()).unwrap();
    db.delete(&vm.id).unwrap();
    let mut bytes = [0; 9];
    let mut check = File::open(new_disk).unwrap();
    check.seek(SeekFrom::Start(1024)).unwrap();
    check.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, *b"backed up");
    drop(check);
    db.delete(&copy.id).unwrap();
}

#[cfg(unix)]
#[test]
fn redirected_ancestor_cannot_receive_a_new_library() {
    let root = scratch();
    let other = scratch();
    let link = root.path().join("redirect");
    std::os::unix::fs::symlink(other.path(), &link).unwrap();
    assert!(Library::open(&link.join("library")).is_err());
    assert_eq!(other.path().read_dir().unwrap().count(), 0);
}
