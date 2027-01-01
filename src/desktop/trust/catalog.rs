//! Verify the CAT while the caller holds deny-write/delete handles on its path.
use std::{ffi::CStr, os::windows::ffi::OsStrExt, path::Path, ptr, slice};

use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    Security::Cryptography::{Catalog::*, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING},
};

#[path = "catalog_chain.rs"]
mod chain;

pub(crate) fn verify_member(path: &Path, digest: &[u8; 32], basename: &str) -> Result<(), String> {
    if basename.is_empty()
        || basename.starts_with('.')
        || basename.ends_with('.')
        || basename.len() > 251
        || !basename
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err("Invalid release catalog member name.".into());
    }
    let wide = windows_path(path)?;
    chain::verify_authenticode(&wide)?;
    check_digest(&wide, digest, &format!("{basename}.bin"))
}

pub(crate) fn verify_image(path: &Path) -> Result<(), String> {
    chain::verify_authenticode(&windows_path(path)?)
}

fn windows_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err("Invalid Windows signature path.".into());
    }
    path.push(0);
    Ok(path)
}

struct Catalog(HANDLE);

impl Drop for Catalog {
    fn drop(&mut self) {
        unsafe { CryptCATClose(self.0) };
    }
}

fn check_digest(path: &[u16], digest: &[u8; 32], name: &str) -> Result<(), String> {
    let handle = unsafe {
        CryptCATOpen(
            path.as_ptr(),
            CRYPTCAT_OPEN_EXISTING,
            0,
            0,
            PKCS_7_ASN_ENCODING | X509_ASN_ENCODING,
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err("Windows could not open the package catalog.".into());
    }
    let catalog = Catalog(handle);
    let mut member = ptr::null_mut();
    let mut data_members = 0;
    let mut indices = 0;
    loop {
        member = unsafe { CryptCATEnumerateMember(catalog.0, member) };
        let Some(entry) = (unsafe { member.as_ref() }) else {
            break;
        };
        if !has_member_name(&catalog, member, name) {
            return Err("The catalog has an unexpected member name.".into());
        }
        let Some(data) = (unsafe { entry.pIndirectData.as_ref() }) else {
            return Err("The catalog member has no indirect data.".into());
        };
        if data.DigestAlgorithm.pszObjId.is_null() {
            return Err("The catalog member has no digest algorithm.".into());
        }
        let algorithm = unsafe { CStr::from_ptr(data.DigestAlgorithm.pszObjId.cast()) };
        // Windows exposes a second SHA-1 index for a New-FileCatalog v2 member.
        // The independent SHA-256 indirect-data entry authenticates the bytes.
        if algorithm == c"1.3.14.3.2.26" && data.Digest.cbData == 20 {
            indices += 1;
            if indices > 1 {
                return Err("Unexpected catalog index entries.".into());
            }
            continue;
        }
        if data_members != 0
            || algorithm != c"2.16.840.1.101.3.4.2.1"
            || !reference_matches(entry.pwszReferenceTag, digest)
            || data.Digest.cbData != 32
            || data.Digest.pbData.is_null()
            || unsafe { slice::from_raw_parts(data.Digest.pbData, 32) } != digest
        {
            return Err("The catalog does not bind the exact package manifest digest.".into());
        }
        data_members += 1;
    }
    if data_members != 1 {
        return Err("The catalog has no SHA-256 package manifest member.".into());
    }
    Ok(())
}

fn has_member_name(catalog: &Catalog, member: *mut CRYPTCATMEMBER, name: &str) -> bool {
    let attr = unsafe { CryptCATGetAttrInfo(catalog.0, member, windows_sys::core::w!("FilePath")) };
    let Some(attr) = (unsafe { attr.as_ref() }) else {
        return false;
    };
    let expected: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    if attr.pbValue.is_null() || attr.cbValue as usize > expected.len() + 2 {
        return false;
    }
    let bytes = unsafe { slice::from_raw_parts(attr.pbValue, attr.cbValue as usize) };
    bytes == expected || bytes.strip_suffix(&[0, 0]) == Some(expected.as_slice())
}

fn reference_matches(tag: *const u16, digest: &[u8; 32]) -> bool {
    if tag.is_null() {
        return false;
    }
    let expected: String = digest.iter().map(|byte| format!("{byte:02X}")).collect();
    // The API returns a NUL-terminated string. Stop on the first mismatch,
    // including an early NUL, so a shorter reference is never over-read.
    expected
        .encode_utf16()
        .chain([0])
        .enumerate()
        .all(|(i, ch)| unsafe { *tag.add(i) == ch })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_catalog_fails_closed() {
        assert!(
            verify_member(
                Path::new("file-that-is-not-a-signed-catalog.cat"),
                &[0; 32],
                "riverswarm-package.json"
            )
            .is_err()
        );
    }

    #[test]
    fn windows_v2_catalog_requires_correct_sha256_and_signed_filename() {
        // New-FileCatalog -CatalogVersion 2.0 over one riverswarm-package.json.bin
        // containing 01 02 03 04; includes the Windows SHA-1 lookup index.
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/desktop/trust/fixtures/windows-sha256-v2.cat");
        let name = "riverswarm-package.json.bin";
        let path = windows_path(&fixture).unwrap();
        let mut digest = [
            0x9f, 0x64, 0xa7, 0x47, 0xe1, 0xb9, 0x7f, 0x13, 0x1f, 0xab, 0xb6, 0xb4, 0x47, 0x29,
            0x6c, 0x9b, 0x6f, 0x02, 0x01, 0xe7, 0x9f, 0xb3, 0xc5, 0x35, 0x6e, 0x6c, 0x77, 0xe8,
            0x9b, 0x6a, 0x80, 0x6a,
        ];
        check_digest(&path, &digest, name).unwrap();
        assert!(check_digest(&path, &digest, "other.bin").is_err());
        // Correct membership in an unsigned catalog still cannot authorize execution.
        assert!(verify_member(&fixture, &digest, "riverswarm-package.json").is_err());
        digest[0] ^= 1;
        assert!(check_digest(&path, &digest, name).is_err());
    }
}
