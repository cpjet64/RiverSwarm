use super::*;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    archive: PathBuf,
    destination: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let cache = std::env::current_dir().unwrap().join(".ci-cache");
        fs::create_dir_all(&cache).unwrap();
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = cache.join(format!("zip-fixture-{}-{epoch}-{seq}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let destination = base.join("new");
        fs::create_dir(&destination).unwrap();
        Self {
            archive: base.join("release.zip"),
            destination,
            base,
        }
    }

    fn pack(&self, names: &[&str], method: CompressionMethod) {
        let file = File::create(&self.archive).unwrap();
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(method);
        for &name in names {
            if name.ends_with('/') {
                writer.add_directory(name, options).unwrap();
            } else {
                writer.start_file(name, options).unwrap();
                writer
                    .write_all(format!("payload for {name}").as_bytes())
                    .unwrap();
            }
        }
        writer.finish().unwrap();
    }

    fn patch(&self, before: &[u8], after: &[u8]) {
        assert_eq!(before.len(), after.len());
        let mut data = fs::read(&self.archive).unwrap();
        let mut changed = 0;
        for index in 0..=data.len() - before.len() {
            if data[index..].starts_with(before) {
                data[index..index + before.len()].copy_from_slice(after);
                changed += 1;
            }
        }
        assert!(changed > 0, "invalid fixture");
        fs::write(&self.archive, data).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.base).expect("clean up the archive fixture");
    }
}

#[test]
fn setup_resource_rejects_trailing_bytes_and_paths_outside_the_payload() {
    let f = Fixture::new();
    f.pack(&FILES, CompressionMethod::Deflated);
    let mut bytes = fs::read(&f.archive).unwrap();
    bytes.push(0);
    assert!(unpack_resource(&bytes, &f.destination).is_err());
    bytes.pop();
    unpack_resource(&bytes, &f.destination).unwrap();
    for name in FILES {
        assert_eq!(
            fs::read(f.destination.join(name)).unwrap(),
            format!("payload for {name}").as_bytes()
        );
    }
    let f = Fixture::new();
    f.pack(
        &["../x", FILES[1], FILES[2], FILES[3], FILES[4]],
        CompressionMethod::Stored,
    );
    assert!(unpack_resource(&fs::read(&f.archive).unwrap(), &f.destination).is_err());
    assert!(!f.base.join("x").exists());
}

#[test]
fn stored_and_deflated_releases_have_exact_bytes() {
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        let fixture = Fixture::new();
        let mut names = FILES.to_vec();
        if method == CompressionMethod::Stored {
            names.push(UPDATER_DIR);
        }
        fixture.pack(&names, method);
        unpack(&fixture.archive, &fixture.destination).unwrap();
        for name in FILES {
            assert_eq!(
                fs::read(fixture.destination.join(name)).unwrap(),
                format!("payload for {name}").as_bytes()
            );
        }
    }
}

#[test]
fn paths_must_equal_the_release_names_byte_for_byte() {
    let bad_names = [
        "../outside.dll",
        "RIVERSWARM.EXE",
        "riverswarm.exe.",
        "updater\\riverswarm-update.exe",
        "riverswarm.exe:data",
        "RIVERS~1.EXE",
        "cuda/driver.dll",
        "con",
        "new.dll",
    ];
    for bad in bad_names {
        let f = Fixture::new();
        // Set the exact raw name in the ZIP to exercise Windows-meaningful separators
        // even with writers that normalize separators when creating an archive.
        let placeholder = "q".repeat(bad.len());
        let mut names = FILES.to_vec();
        names.push(&placeholder);
        f.pack(&names, CompressionMethod::Stored);
        f.patch(placeholder.as_bytes(), bad.as_bytes());
        assert!(unpack(&f.archive, &f.destination).is_err(), "{bad}");
        assert!(fs::read_dir(&f.destination).unwrap().next().is_none());
        assert!(!f.base.join("outside.dll").exists());
    }
}

#[test]
fn rejects_duplicate_and_missing_entries() {
    let f = Fixture::new();
    f.pack(&FILES[..4], CompressionMethod::Stored);
    assert!(unpack(&f.archive, &f.destination).is_err());
    let mut names = FILES.to_vec();
    names.push("duplicate1.exe");
    f.pack(&names, CompressionMethod::Stored);
    f.patch(b"duplicate1.exe", b"riverswarm.exe");
    assert!(unpack(&f.archive, &f.destination).is_err());
    assert!(fs::read_dir(&f.destination).unwrap().next().is_none());
}

#[test]
fn rejects_link_and_oversize_metadata_before_writing() {
    for change in ["reparse", "symbolic", "size"] {
        let f = Fixture::new();
        f.pack(&FILES, CompressionMethod::Stored);
        let mut data = fs::read(&f.archive).unwrap();
        let start = data.windows(4).position(|m| m == b"PK\x01\x02").unwrap();
        match change {
            "reparse" => data[start + 38..start + 42].copy_from_slice(&REPARSE_POINT.to_le_bytes()),
            "symbolic" => {
                data[start + 5] = 3; // Unix
                data[start + 38..start + 42].copy_from_slice(&(0o120777u32 << 16).to_le_bytes());
            }
            _ => data[start + 24..start + 28].copy_from_slice(&0x7fff_ffffu32.to_le_bytes()),
        }
        fs::write(&f.archive, &data).unwrap();
        assert!(unpack(&f.archive, &f.destination).is_err(), "{change}");
        assert!(fs::read_dir(&f.destination).unwrap().next().is_none());
    }
}

#[test]
fn modified_payload_with_stale_crc_is_rejected() {
    let f = Fixture::new();
    f.pack(&FILES, CompressionMethod::Stored);
    f.patch(b"payload for riverswarm.exe", b"changed for riverswarm.exe");
    assert!(unpack(&f.archive, &f.destination).is_err());
}

#[test]
fn existing_staging_content_survives() {
    let f = Fixture::new();
    let preserved = f.destination.join("riverswarm.exe");
    fs::write(&preserved, b"local file").unwrap();
    f.pack(&FILES, CompressionMethod::Deflated);
    assert!(unpack(&f.archive, &f.destination).is_err());
    assert_eq!(fs::read(&preserved).unwrap(), b"local file");
}
