//! Strict, shared reader for the installed resource and portable download.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use zip::{CompressionMethod, ZipArchive};

const FILES: [&str; 5] = [
    "riverswarm.exe",
    "riverswarm-desktop.exe",
    "updater/riverswarm-update.exe",
    "riverswarm-package.json",
    "riverswarm-package.cat",
];
const UPDATER_DIR: &str = "updater/";
const MIB: u64 = 1024 * 1024;
const MAX_BYTES: u64 = 2048 * MIB - 1;
// The release packager creates an ordinary single-disk ZIP without an archive comment.
const FOOTER_LEN: usize = 22;
const MAX_DIRECTORY_BYTES: u32 = 128 * 1024;
const REPARSE_POINT: u32 = 0x400;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const READ_ATTRIBUTES: u32 = 0x80;
const SHARE_READ: u32 = 1;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn pin_directory(path: &Path) -> io::Result<File> {
    let handle = OpenOptions::new()
        .access_mode(READ_ATTRIBUTES)
        .share_mode(SHARE_READ)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(path)?;
    let attributes = handle.metadata()?;
    if !attributes.is_dir() || attributes.file_attributes() & REPARSE_POINT != 0 {
        return Err(invalid("expected an ordinary staging directory"));
    }
    Ok(handle)
}

fn word(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn dword(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

// Bound parser allocations and check the raw central record count, before ZipArchive
// indexes entries by name. Duplicate records must not collapse to a valid inventory.
fn central_count(file: &mut (impl Read + Seek)) -> io::Result<usize> {
    let size = file.seek(SeekFrom::End(0))?;
    if !(FOOTER_LEN as u64..=MAX_BYTES).contains(&size) {
        return Err(invalid("unexpected ZIP length"));
    }
    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))?;
    let mut footer = [0; FOOTER_LEN];
    file.read_exact(&mut footer)?;
    let count = usize::from(word(&footer[10..12]));
    let length = dword(&footer[12..16]);
    let offset = u64::from(dword(&footer[16..20]));
    if &footer[..8] != b"PK\x05\x06\0\0\0\0"
        || footer[8..10] != footer[10..12]
        || footer[20..22] != [0, 0]
        || !(FILES.len()..=FILES.len() + 1).contains(&count)
        || length > MAX_DIRECTORY_BYTES
        || offset + u64::from(length) + FOOTER_LEN as u64 != size
    {
        return Err(invalid("invalid release ZIP directory"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut records = vec![0; length as usize];
    file.read_exact(&mut records)?;
    let mut bytes = records.as_slice();
    for _ in 0..count {
        if bytes.len() < 46 || &bytes[..4] != b"PK\x01\x02" {
            return Err(invalid("unexpected central directory entry"));
        }
        let extra = usize::from(word(&bytes[28..30]))
            + usize::from(word(&bytes[30..32]))
            + usize::from(word(&bytes[32..34]));
        bytes = bytes
            .get(46 + extra..)
            .ok_or_else(|| invalid("truncated ZIP entry"))?;
    }
    if !bytes.is_empty() {
        return Err(invalid("unaccounted central directory data"));
    }
    file.rewind()?;
    Ok(count)
}

fn check_inventory(zip: &mut ZipArchive<impl Read + Seek>, count: usize) -> io::Result<()> {
    if zip.len() != count || zip.has_overlapping_files()? {
        return Err(invalid("duplicate or overlapping ZIP entries"));
    }
    let mut found = [false; FILES.len()];
    let mut total = 0u64;
    for index in 0..count {
        let entry = zip.by_index(index)?;
        if entry.is_symlink()
            || entry.encrypted()
            || entry.external_attributes() & REPARSE_POINT != 0
            || !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
        {
            return Err(invalid("unsupported ZIP entry type"));
        }
        let mode = entry.unix_mode().unwrap_or(0) & 0o170000;
        if entry.name_raw() == UPDATER_DIR.as_bytes() {
            if !entry.is_dir() || entry.size() != 0 || !matches!(mode, 0 | 0o040000) {
                return Err(invalid("invalid updater directory entry"));
            }
            continue;
        }
        let id = FILES
            .iter()
            .position(|&name| name.as_bytes() == entry.name_raw())
            .ok_or_else(|| invalid("unexpected release archive path"))?;
        let limit = match FILES[id] {
            "riverswarm-package.json" => MIB,
            "riverswarm-package.cat" => 4 * MIB,
            _ => 1024 * MIB,
        };
        if found[id]
            || !entry.is_file()
            || !matches!(mode, 0 | 0o100000)
            || entry.size() == 0
            || entry.size() > limit
        {
            return Err(invalid("invalid release file metadata"));
        }
        found[id] = true;
        total += entry.size();
    }
    if found.contains(&false) || total > MAX_BYTES {
        return Err(invalid("incomplete or oversized release ZIP"));
    }
    Ok(())
}

fn open(archive: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(archive)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(invalid("expected a regular release ZIP"));
    }
    Ok(file)
}

fn extract(mut file: impl Read + Seek, root: &Path) -> io::Result<()> {
    let _root_guard = pin_directory(root)?;
    if fs::read_dir(root)?.next().transpose()?.is_some() {
        return Err(invalid("ZIP staging directory must be empty"));
    }
    let count = central_count(&mut file)?;
    let mut zip = ZipArchive::new(file)?;
    check_inventory(&mut zip, count)?;
    let directory = root.join("updater");
    fs::create_dir(&directory)?;
    let _child_guard = pin_directory(&directory)?;
    for name in FILES {
        let entry = zip.by_name(name)?;
        let size = entry.size();
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(root.join(name))?;
        let copied = io::copy(&mut entry.take(size + 1), &mut target)?;
        if copied != size {
            return Err(invalid("incorrect expanded release file size"));
        }
        target.sync_all()?;
    }
    Ok(())
}

// The caller owns the private staging parent and discards incomplete candidates on error.
pub fn unpack(archive: &Path, new_root: &Path) -> Result<(), String> {
    open(archive)
        .and_then(|file| extract(file, new_root))
        .map_err(|error| format!("Cannot extract portable update: {error}"))
}

pub fn unpack_resource(bytes: &[u8], new_root: &Path) -> Result<(), String> {
    extract(io::Cursor::new(bytes), new_root)
        .map_err(|error| format!("Cannot extract RiverSwarm Setup: {error}"))
}

#[cfg(test)]
mod tests;
