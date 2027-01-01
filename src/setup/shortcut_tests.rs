use super::*;

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(".ci-cache");
        fs::create_dir_all(&base).unwrap();
        let mut id = GUID::from_u128(0);
        check(unsafe { CoCreateGuid(&mut id) }, "allocate a fixture name").unwrap();
        let path = base.join(format!(
            "shortcut-test-{:08x}-{:016x}",
            id.data1,
            u64::from_be_bytes(id.data4)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("fixture.lnk"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn shell_reads_back_the_expected_target_working_directory_and_icon_for_both_scopes() {
    let fixture = Fixture::new();
    let path = fixture.0.join("fixture.lnk");
    for (scope, other) in [(Scope::System, Scope::User), (Scope::User, Scope::System)] {
        create(scope, &path).unwrap();
        assert!(owned(scope, &path).unwrap());
        assert!(!owned(other, &path).unwrap());
        let root = scope.directory().unwrap();
        with_link(|link| {
            link.load(&path)?;
            let mut directory = [0u16; 260];
            let mut icon = [0u16; 260];
            let mut index = -1;
            unsafe {
                check(
                    (link.link.vtable().get_working)(link.link.0, directory.as_mut_ptr(), 260),
                    "read the working directory",
                )?;
                check(
                    (link.link.vtable().get_icon)(link.link.0, icon.as_mut_ptr(), 260, &mut index),
                    "read the icon path",
                )?;
            }
            let string = |buffer: &[u16]| {
                OsString::from_wide(&buffer[..buffer.iter().position(|&c| c == 0).unwrap()])
            };
            assert_eq!(Path::new(&string(&directory)), root);
            assert_eq!(
                Path::new(&string(&icon)),
                root.join("riverswarm-desktop.exe")
            );
            assert_eq!(index, 0);
            Ok(())
        })
        .unwrap();
        fs::remove_file(&path).unwrap();
    }
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
}

#[test]
fn existing_files_and_customized_shortcuts_are_preserved() {
    let fixture = Fixture::new();
    let path = fixture.0.join("fixture.lnk");
    assert!(!owned(Scope::User, &path).unwrap());
    fs::write(&path, b"user file").unwrap();
    assert!(create(Scope::User, &path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"user file");
    assert!(!owned(Scope::User, &path).unwrap());
    fs::remove_file(&path).unwrap();
    let root = Scope::User.directory().unwrap();
    with_link(|link| {
        let args = wide(OsStr::new("--custom-launch"))?;
        check(
            unsafe { (link.link.vtable().set_arguments)(link.link.0, args.as_ptr()) },
            "set fixture arguments",
        )?;
        link.save(&root, &path)
    })
    .unwrap();
    assert!(!owned(Scope::User, &path).unwrap());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}

#[test]
fn relative_and_unc_paths_fail_before_shell_access() {
    assert!(check_local(Path::new("relative.lnk")).is_err());
    assert!(check_local(Path::new(r"C:\unknown\..\link.lnk")).is_err());
    assert!(check_local(Path::new(r"\\unreachable.invalid\share\example.lnk")).is_err());
}

#[test]
fn canonicalized_local_staging_directory_supports_new_shortcuts() {
    let fixture = Fixture::new();
    let local = fixture.0.canonicalize().unwrap();
    let path = local.join("fixture.lnk");
    create(Scope::User, &path).unwrap();
    assert!(owned(Scope::User, &path).unwrap());
}
