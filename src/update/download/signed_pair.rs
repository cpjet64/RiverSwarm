//! The standard suite proves missing, partial and unsigned inputs fail closed.
//! Test-SignedUpdatePair.ps1 requires the explicit positive receipt before accepting a release.
use super::TestRoot;
use crate::update::{
    download::{Downloads, VerifiedDownload, cache},
    file_sha256,
};
use riverswarm::update_trust::{VerifiedAsset, verify_asset};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[path = "signed_portable.rs"]
mod portable;

const PREVIOUS: &str = "0.1.0-rc.1";
const CURRENT: &str = "0.1.0";
const SETUP: &str = "-setup.exe";
const ZIP: &str = ".zip";

struct Candidate {
    dir: PathBuf,
    version: &'static str,
}

impl Candidate {
    fn new(dir: OsString, version: &'static str) -> Result<Self, String> {
        let dir = PathBuf::from(dir);
        if !dir.is_absolute() || !dir.is_dir() {
            return Err(format!(
                "Expected an existing absolute artifact directory for {version}."
            ));
        }
        Ok(Self { dir, version })
    }

    fn name(&self, suffix: &str) -> String {
        format!("RiverSwarm-{}-windows-x64{suffix}", self.version)
    }

    fn verified(&self, suffix: &str) -> Result<(PathBuf, VerifiedAsset), String> {
        let name = self.name(suffix);
        let path = self.dir.join(&name);
        let guard = verify_asset(&path, &self.dir.join(format!("{name}.cat")), &name)?;
        let digest = hex(guard.sha256());
        if file_sha256(&path)? != digest {
            return Err(format!("Whole-file digest mismatch: {name}"));
        }
        Ok((path, guard))
    }

    fn stage_portable<'a>(&self, downloads: &'a mut Downloads) -> VerifiedDownload<'a> {
        // The transfer boundary is local for this test. Use the same Windows
        // staging lease, authenticated asset guard and transaction as the updater.
        let (source, original) = self.verified(ZIP).unwrap();
        let name = self.name(ZIP);
        for basename in [&name, &format!("{name}.cat")] {
            let mut input = File::open(self.dir.join(basename)).unwrap();
            let mut out = cache::begin(
                downloads.receipt.as_mut().unwrap(),
                &downloads.directory,
                basename,
            )
            .unwrap();
            io::copy(&mut input, &mut out).unwrap();
            out.sync_all().unwrap();
        }
        let path = downloads.directory.join(&name);
        let guard = verify_asset(
            &path,
            &downloads.directory.join(format!("{name}.cat")),
            &name,
        )
        .unwrap();
        assert_eq!(
            guard.sha256(),
            original.sha256(),
            "staging changed {}",
            source.display()
        );
        VerifiedDownload {
            path,
            _signature: guard,
            _downloads: downloads,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn input_dirs(
    previous: Option<OsString>,
    current: Option<OsString>,
) -> Result<(Candidate, Candidate), String> {
    let old = Candidate::new(
        previous.ok_or("Previous signed candidate directory is missing.")?,
        PREVIOUS,
    )?;
    let new = Candidate::new(
        current.ok_or("Current signed candidate directory is missing.")?,
        CURRENT,
    )?;
    if old.dir.canonicalize().map_err(|e| e.to_string())?
        == new.dir.canonicalize().map_err(|e| e.to_string())?
    {
        return Err(
            "Provide distinct artifact directories for the predecessor and release.".into(),
        );
    }
    Ok((old, new))
}

fn altered_byte(file: &mut File, suffix: &str) {
    let offset = if suffix == SETUP {
        // PE checksum lies outside the Authenticode image digest. The detached
        // CAT binds the entire file, including this otherwise omitted field.
        file.seek(SeekFrom::Start(0x3c)).unwrap();
        let mut lfanew = [0; 4];
        file.read_exact(&mut lfanew).unwrap();
        u64::from(u32::from_le_bytes(lfanew)) + 4 + 20 + 64
    } else {
        0
    };
    file.seek(SeekFrom::Start(offset)).unwrap();
    let mut byte = [0];
    file.read_exact(&mut byte).unwrap();
    file.seek(SeekFrom::Start(offset)).unwrap();
    file.write_all(&[byte[0] ^ 1]).unwrap();
    file.sync_all().unwrap();
}

fn copy_scratch(source: &Path, target: &Path) {
    io::copy(
        &mut File::open(source).unwrap(),
        &mut File::create(target).unwrap(),
    )
    .unwrap();
}

fn inspect_asset(candidate: &Candidate, other: &Candidate, suffix: &str, scratch: &Path) -> String {
    let (original, guard) = candidate.verified(suffix).unwrap();
    let name = candidate.name(suffix);
    let test_dir = scratch.join(&name);
    fs::create_dir(&test_dir).unwrap();
    let copy = test_dir.join(&name);
    let cat = test_dir.join(format!("{name}.cat"));
    copy_scratch(&original, &copy);
    copy_scratch(&other.dir.join(format!("{}.cat", other.name(suffix))), &cat);
    assert!(
        verify_asset(&copy, &cat, &name).is_err(),
        "wrong-version catalog accepted for {name}"
    );
    copy_scratch(&candidate.dir.join(format!("{name}.cat")), &cat);
    let exact = verify_asset(&copy, &cat, &name).unwrap();
    assert_eq!(exact.sha256(), guard.sha256());
    drop(exact);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&copy)
        .unwrap();
    altered_byte(&mut file, suffix);
    drop(file);
    assert!(
        verify_asset(&copy, &cat, &name).is_err(),
        "modified {name} passed verification"
    );
    hex(guard.sha256())
}

fn incomplete_or_unsigned_inputs_fail(base: &Path) {
    let raw = || Some(base.as_os_str().to_owned());
    assert!(input_dirs(None, raw()).is_err());
    assert!(input_dirs(raw(), None).is_err());
    assert!(input_dirs(raw(), raw()).is_err());
    let candidate = Candidate::new(raw().unwrap(), PREVIOUS).unwrap();
    for suffix in [SETUP, ZIP] {
        let name = candidate.name(suffix);
        assert!(
            candidate.verified(suffix).is_err(),
            "missing {name} accepted"
        );
        fs::write(base.join(&name), b"unsigned fixture").unwrap();
        fs::write(base.join(format!("{name}.cat")), b"invalid catalog").unwrap();
        assert!(
            candidate.verified(suffix).is_err(),
            "unsigned {name} accepted"
        );
    }
}

#[test]
fn candidate_pair_requires_verified_bytes_and_preserves_portable_state() {
    let scratch = TestRoot::new();
    let previous = std::env::var_os("RIVERSWARM_PAIR_PREVIOUS");
    let current = std::env::var_os("RIVERSWARM_PAIR_CURRENT");
    if previous.is_none() && current.is_none() {
        incomplete_or_unsigned_inputs_fail(&scratch.0);
        return;
    }
    let (old, new) = input_dirs(previous, current).unwrap();
    let old_setup = inspect_asset(&old, &new, SETUP, &scratch.0);
    let new_setup = inspect_asset(&new, &old, SETUP, &scratch.0);
    let old_zip = inspect_asset(&old, &new, ZIP, &scratch.0);
    let new_zip = inspect_asset(&new, &old, ZIP, &scratch.0);
    assert_ne!(old_setup, new_setup);
    assert_ne!(old_zip, new_zip);
    portable::exercise(&old, &new, &scratch.0);
    println!(
        "RIVERSWARM_SIGNED_PAIR_OK old={PREVIOUS} new={CURRENT} old_setup={old_setup} old_zip={old_zip} new_setup={new_setup} new_zip={new_zip}"
    );
}
