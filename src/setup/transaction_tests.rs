use super::*;
use crate::setup::SESSION;
use riverswarm::install::Scope;
use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::FILE_SHARE_READ, System::Threading::CREATE_NO_WINDOW,
};

// No registration or known-folder writes. These exercise real NTFS handles and
// journal boundaries. The two production registry hives are covered in the VM.
struct Fixture {
    base: PathBuf,
    paths: Locations,
}

impl Fixture {
    fn new() -> Self {
        let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join(".ci-cache");
        fs::create_dir_all(&cache).unwrap();
        let base = cache.join(format!("setup-transaction-{}", files::tag().unwrap()));
        fs::create_dir(&base).unwrap();
        let paths = Locations {
            scope: Scope::User,
            root: base.join("RiverSwarm"),
            link: base.join("test.lnk"),
        };
        fs::create_dir(&paths.root).unwrap();
        Self { base, paths }
    }

    fn prepare(&self, before: bool, after: bool) -> Journal {
        let p = &self.paths;
        for folder in [
            "updater",
            ".riverswarm-setup/new/updater",
            ".riverswarm-setup/old/updater",
        ] {
            fs::create_dir_all(p.root.join(folder)).unwrap();
        }
        for name in OWNED {
            if before {
                fs::write(p.live(name), format!("old {name}")).unwrap();
            }
            if after {
                fs::write(p.work().join("new").join(name), format!("new {name}")).unwrap();
            }
        }
        Journal::snapshot(
            p,
            &p.work(),
            before.then(|| "0.1.0-rc.1".into()),
            after.then(|| "0.1.0".into()),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            self.base.parent(),
            Some(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(".ci-cache")
                    .as_path()
            )
        );
        assert!(
            self.base
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("setup-transaction-")
        );
        fs::remove_dir_all(&self.base).unwrap();
    }
}

#[test]
fn every_interruption_boundary_is_retryable_during_install_upgrade_and_uninstall() {
    for (before, after) in [(false, true), (true, true), (true, false)] {
        for count in 0..=OWNED.len() {
            let f = Fixture::new();
            let p = &f.paths;
            let plan = f.prepare(before, after);
            for name in ["cuda", "d3dlayers"] {
                fs::create_dir(p.root.join(name)).unwrap();
                fs::write(p.root.join(name).join("local.dll"), b"mine").unwrap();
            }
            for index in 0..count {
                plan.promote(p, index).unwrap();
            }
            let recovered = Journal::read(p, INTENT).unwrap();
            recovered.restore_files(p).unwrap();
            recovered.restore_files(p).unwrap();
            for name in OWNED {
                if before {
                    assert_eq!(
                        fs::read(p.live(name)).unwrap(),
                        format!("old {name}").as_bytes()
                    );
                } else {
                    assert!(!p.live(name).exists());
                }
            }
            finish(p).unwrap();
            assert!(!p.work().join(INTENT).exists());
            recover(p).unwrap();
            assert!(!p.work().exists());
            for name in ["cuda", "d3dlayers"] {
                assert_eq!(
                    fs::read(p.root.join(name).join("local.dll")).unwrap(),
                    b"mine"
                );
            }
        }
    }
}

#[test]
fn denied_late_shortcut_swap_restores_all_files_exactly() {
    let f = Fixture::new();
    let p = &f.paths;
    let plan = f.prepare(true, true);
    let _busy = reader(&p.link);
    for index in 0..OWNED.len() - 1 {
        plan.promote(p, index).unwrap();
    }
    assert_eq!(
        fs::read(p.live(CACHE)).unwrap(),
        b"new riverswarm-setup.exe"
    );
    assert!(plan.change_link(p).is_err());
    plan.restore_files(p).unwrap();
    assert_eq!(
        fs::read(p.live(CACHE)).unwrap(),
        b"old riverswarm-setup.exe"
    );
    assert_eq!(fs::read(&p.link).unwrap(), b"old start.lnk");
}

#[test]
fn invalid_backup_or_unrelated_replacement_is_preserved_for_recovery() {
    let f = Fixture::new();
    let p = &f.paths;
    let plan = f.prepare(true, true);
    plan.promote(p, 0).unwrap();
    fs::write(p.work().join("old").join(OWNED[0]), b"wrong old file").unwrap();
    assert!(plan.restore_files(p).is_err());
    assert_eq!(fs::read(p.live(OWNED[0])).unwrap(), b"new riverswarm.exe");
    fs::write(p.live(OWNED[0]), b"foreign").unwrap();
    assert!(plan.restore_files(p).is_err());
    assert_eq!(fs::read(p.live(OWNED[0])).unwrap(), b"foreign");
    assert!(p.work().join(INTENT).is_file());
}

#[test]
fn a_journal_cannot_select_another_scope_filename_or_invalid_source() {
    let f = Fixture::new();
    let mut plan = f.prepare(true, true);
    plan.scope = "system".into();
    assert!(plan.validate(&f.paths).is_err());
    plan.scope = "user".into();
    plan.new[1] = Some("../data".into());
    assert!(plan.validate(&f.paths).is_err());
    fs::write(f.paths.work().join(INTENT), br#"{"path":"C:/Other"}"#).unwrap();
    assert!(Journal::read(&f.paths, INTENT).is_err());
}

fn reader(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .unwrap()
}

#[test]
fn retry_after_an_early_stop_or_final_marker_removal_preserves_unrelated_files() {
    let f = Fixture::new();
    let p = &f.paths;
    File::create(p.live(SESSION)).unwrap();
    fs::write(p.live("mine"), b"not managed").unwrap();
    let _lock = files::exclusive(&p.live(SESSION), false).unwrap();
    super::super::maintenance::ensure_vacant(p).unwrap();
    begin(&p.work()).unwrap();
    fs::create_dir(p.work().join("new")).unwrap();
    fs::write(p.work().join("new").join(CACHE), b"partial").unwrap();
    fs::write(p.work().join(DRAFT), b"incomplete").unwrap();
    recover(p).unwrap();
    assert!(!p.work().exists());
    fs::create_dir(p.work()).unwrap();
    recover(p).unwrap();
    assert!(!p.work().exists());
    fs::create_dir(p.work()).unwrap();
    fs::write(p.work().join("another app"), b"unknown").unwrap();
    assert!(recover(p).is_err());
    assert_eq!(fs::read(p.work().join("another app")).unwrap(), b"unknown");
    fs::write(p.live(OWNED[0]), b"portable copy").unwrap();
    assert!(super::super::maintenance::ensure_vacant(p).is_err());
    assert_eq!(fs::read(p.live(OWNED[0])).unwrap(), b"portable copy");
    assert_eq!(fs::read(p.live("mine")).unwrap(), b"not managed");
}

#[test]
fn desktop_sessions_block_maintenance_and_untrusted_links_are_never_mutated() {
    let f = Fixture::new();
    let lock = f.paths.live(SESSION);
    let writer = files::exclusive(&lock, true).unwrap();
    assert!(File::open(&lock).is_err());
    drop(writer);
    let session = reader(&lock);
    assert_eq!(files::exclusive(&lock, false).unwrap_err().code, 1618);
    drop(session);
    let mine = f.base.join("mine");
    fs::hard_link(&lock, &mine).unwrap();
    assert!(files::exclusive(&lock, false).is_err());
    assert!(files::remove_file(&lock).is_err());
    assert!(mine.exists() && lock.exists());
}

#[test]
fn cached_uninstall_retires_only_its_own_running_image_without_reboot() {
    const RUNNER: &str = "RIVERSWARM_SETUP_RETIRE_CHILD";
    let exe = std::env::current_exe().unwrap();
    if let Some(tag) = std::env::var_os(RUNNER) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(".ci-cache");
        assert_eq!(tag.len(), "setup-transaction-".len() + 32);
        assert!(tag.to_string_lossy().starts_with("setup-transaction-"));
        assert_eq!(exe, base.join(tag).join("RiverSwarm").join(CACHE));
        let hash = files::hash(&exe).unwrap().unwrap();
        retire::remove(&exe, &hash).unwrap();
        return;
    }
    let fixture = Fixture::new();
    let root = &fixture.paths.root;
    let image = root.join(CACHE);
    fs::copy(&exe, &image).unwrap();
    fs::write(root.join("user data"), b"precious").unwrap();
    let child = Command::new(&image)
        .env(RUNNER, fixture.base.file_name().unwrap())
        .args(["--exact", "setup::transaction::tests::cached_uninstall_retires_only_its_own_running_image_without_reboot"])
        .creation_flags(CREATE_NO_WINDOW).output().unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while fs::read_dir(root).unwrap().count() > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    assert_eq!(fs::read(root.join("user data")).unwrap(), b"precious");
}
