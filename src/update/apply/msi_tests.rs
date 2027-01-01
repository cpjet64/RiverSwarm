use super::*;
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const RELEASE: &str = "2.3.4-rc.1+build.17";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let parent = std::env::current_dir().unwrap().join(".ci-cache");
        fs::create_dir_all(&parent).unwrap();
        let root = parent.join(format!(
            "msi native {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> PathBuf {
        self.0.join("candidate release.msi")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.path().exists() {
            fs::remove_file(self.path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn execute_sql(api: &Msi, db: u32, sql: &str) {
    let sql = wide(sql.as_ref()).unwrap();
    let view = api
        .handle("create fixture view", |out| unsafe {
            (api.view)(db, sql.as_ptr(), out)
        })
        .unwrap();
    success("execute fixture SQL", unsafe { (api.execute)(view.id, 0) }).unwrap();
}

fn build_database(path: &Path, template: &str, override_row: Option<(&str, &str)>) {
    type Commit = unsafe extern "system" fn(u32) -> u32;
    type SetProperty =
        unsafe extern "system" fn(u32, u32, u32, i32, *const c_void, *const u16) -> u32;
    let api = Msi::load().unwrap();
    let target = wide(path.as_os_str()).unwrap();
    let db = api
        .handle("create fixture MSI", |out| unsafe {
            (api.open)(
                target.as_ptr(),
                3usize as *const u16, /* MSIDBOPEN_CREATE */
                out,
            )
        })
        .unwrap();
    execute_sql(
        &api,
        db.id,
        "CREATE TABLE `Property` (`Property` CHAR(72) NOT NULL, `Value` CHAR(255) NOT NULL PRIMARY KEY `Property`)",
    );
    for (key, default) in [
        ("Manufacturer", "RiverSwarm"),
        ("ProductName", "RiverSwarm"),
        ("ProductVersion", "2.3.4"),
        ("RIVERSWARM_RELEASE_VERSION", RELEASE),
        ("UpgradeCode", FAMILY),
    ] {
        let value = override_row
            .filter(|(name, _)| *name == key)
            .map_or(default, |(_, v)| v);
        execute_sql(
            &api,
            db.id,
            &format!("INSERT INTO `Property` (`Property`, `Value`) VALUES ('{key}', '{value}')"),
        );
    }
    let summary = api
        .handle("open summary for fixture", |out| unsafe {
            (api.summary)(db.id, null(), 1, out)
        })
        .unwrap();
    let template = wide(template.as_ref()).unwrap();
    unsafe {
        let set: SetProperty = symbol(&api._dll, b"MsiSummaryInfoSetPropertyW\0").unwrap();
        let save: Commit = symbol(&api._dll, b"MsiSummaryInfoPersist\0").unwrap();
        let commit: Commit = symbol(&api._dll, b"MsiDatabaseCommit\0").unwrap();
        success(
            "set template",
            set(summary.id, 7, 30, 0, null(), template.as_ptr()),
        )
        .unwrap();
        success("save template", save(summary.id)).unwrap();
        drop(summary);
        success("commit fixture", commit(db.id)).unwrap();
    }
}

#[test]
fn reads_real_x64_msi_and_requires_full_release_version() {
    let fixture = Fixture::new();
    build_database(&fixture.path(), "x64;1033", None);
    validate_package(&fixture.path(), RELEASE).unwrap();
    assert!(
        validate_package(&fixture.path(), "2.3.4")
            .unwrap_err()
            .contains("RIVERSWARM_RELEASE_VERSION")
    );
    assert!(validate_package(&fixture.path(), "2.3.4-rc.1+build.18").is_err());
}

#[test]
fn rejects_misidentified_msi_databases_before_launch() {
    for (field, value) in [
        ("Manufacturer", "Other"),
        ("ProductName", "Other"),
        ("UpgradeCode", "{AAAAAAAA-1111-2222-3333-000000000000}"),
        ("ProductVersion", "2.3.3"),
        ("RIVERSWARM_RELEASE_VERSION", "2.3.4"),
    ] {
        let fixture = Fixture::new();
        build_database(&fixture.path(), "x64;1033", Some((field, value)));
        assert!(
            validate_package(&fixture.path(), RELEASE).is_err(),
            "accepted wrong {field}"
        );
    }
    for template in ["Intel;1033", "Arm64;1033", "x64,Intel;1033"] {
        let fixture = Fixture::new();
        build_database(&fixture.path(), template, None);
        assert!(
            validate_package(&fixture.path(), RELEASE)
                .unwrap_err()
                .contains("architecture")
        );
    }
}

#[test]
fn distinguishes_portable_and_installed_roots_by_directory_identity() {
    let installed = Fixture::new();
    let portable = Fixture::new();
    let reg = Some((installed.0.as_path(), OsStr::new(RELEASE)));
    assert!(match_registration(&installed.0.join("."), true, RELEASE, reg).is_ok());
    assert!(match_registration(&installed.0, true, "0.1.0", reg).is_err());
    assert!(match_registration(&installed.0, false, RELEASE, reg).is_err());
    assert!(match_registration(&portable.0, false, "0.1.0", reg).is_ok());
    assert!(match_registration(&portable.0, true, RELEASE, reg).is_err());
    assert!(match_registration(&portable.0, false, RELEASE, None).is_ok());
    assert!(match_registration(&installed.0, true, RELEASE, None).is_err());
    assert!(
        match_registration(
            &portable.0,
            true,
            RELEASE,
            Some(("relative".as_ref(), RELEASE.as_ref()))
        )
        .is_err()
    );
}

#[test]
fn reads_missing_registration_without_writing_to_the_registry() {
    let subkey = format!(
        r"Software\RiverSwarm\Tests\Unregistered-{}",
        std::process::id()
    );
    assert!(Key::open(&subkey).unwrap().is_none());
    let unregistered = Fixture::new();
    assert!(check_registration(&unregistered.0, true, RELEASE).is_err());
}

#[test]
fn checks_installer_version_limits() {
    assert_eq!(
        numeric_core("255.255.65535+preview").unwrap(),
        "255.255.65535"
    );
    for invalid in [
        "",
        "001.2.3",
        "256.0.1",
        "0.256.0",
        "0.0.65536",
        "1.2",
        "0.0.1.2",
        "0.0.+1",
    ] {
        assert!(numeric_core(invalid).is_err(), "accepted {invalid}");
    }
}

#[test]
fn constructs_quiet_system_installer_command_and_checks_exit_codes() {
    assert!(installer_command(Path::new("relative.msi")).is_err());
    let fixture = Fixture::new();
    let command = installer_command(&fixture.path()).unwrap();
    let exe = Path::new(command.get_program());
    assert!(exe.is_absolute() && exe.ends_with("msiexec.exe") && exe.is_file());
    assert_eq!(command.get_current_dir(), exe.parent());
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        [
            OsStr::new("/i"),
            fixture.path().as_os_str(),
            OsStr::new("/qn"),
            OsStr::new("/norestart")
        ]
    );
    assert!(install_result(Some(0)).is_ok());
    assert!(install_result(Some(3010)).is_ok());
    for code in [Some(1603), Some(1641), Some(1618), None] {
        assert!(install_result(code).is_err());
    }
}

#[test]
fn invalid_or_locked_files_cannot_reach_installer() {
    let fixture = Fixture::new();
    fs::write(fixture.path(), b"invalid MSI").unwrap();
    assert!(
        install(&fixture.path(), RELEASE)
            .unwrap_err()
            .contains("open MSI read-only")
    );
    let _write_lock = OpenOptions::new()
        .write(true)
        .share_mode(0)
        .open(fixture.path())
        .unwrap();
    assert!(
        install(&fixture.path(), RELEASE)
            .unwrap_err()
            .contains("Cannot lock")
    );
}
