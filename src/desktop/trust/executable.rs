use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use super::{ASSET_LIMIT, catalog, digest, locks::HeldFiles};

/// The catalog's .sha256.bin record contains the whole signed PE's lower-case hex digest.
/// Its 64 bytes are an opaque member, so Windows does not normalize the PE before hashing.
pub(super) fn hash_record_digest(raw: &[u8; 32]) -> Result<[u8; 32], String> {
    let ascii = raw
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    digest::sha256(ascii.as_bytes())
}

pub(super) fn verified_digest(held: &mut HeldFiles, image: &Path) -> Result<[u8; 32], String> {
    if !image
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || !image.file_name().is_some_and(super::locks::plain_component)
    {
        return Err("Expected a Windows setup executable.".into());
    }
    let (file, _) = held.lock_file(image, ASSET_LIMIT)?;
    if !is_x64_executable(file).map_err(|e| format!("Cannot read the setup PE header ({e})."))? {
        return Err("Expected a Windows x64 executable image.".into());
    }
    file.rewind().map_err(|e| e.to_string())?;
    let hash = digest::sha256(file)?;
    catalog::verify_image(image)?;
    Ok(hash)
}

fn is_x64_executable(file: &mut File) -> std::io::Result<bool> {
    // DOS e_lfanew points to the PE signature, 20-byte COFF header, then optional header.
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    if !dos.starts_with(b"MZ") {
        return Ok(false);
    }
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    if offset < 64 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe)?;
    let flags = u16::from_le_bytes([pe[22], pe[23]]);
    Ok(pe.starts_with(b"PE\0\0")
        && u16::from_le_bytes([pe[4], pe[5]]) == 0x8664
        && u16::from_le_bytes([pe[20], pe[21]]) >= 2
        && u16::from_le_bytes([pe[24], pe[25]]) == 0x20b
        && flags & 0x2002 == 0x0002) // executable image, excluding DLL images
}
