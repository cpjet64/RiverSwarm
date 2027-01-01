use std::{collections::BTreeMap, ffi::c_void, ptr};

use serde::Deserialize;
use windows_sys::Win32::Security::Cryptography::CryptHashCertificate2;
use windows_sys::core::w;

pub(super) const BOOTSTRAP: &[&str] = &[
    "updater/Update.ps1",
    "updater/Release.ps1",
    "updater/Trust.ps1",
    "updater/Paths.ps1",
    "updater/Inventory.ps1",
    "updater/Archive.ps1",
    "updater/Transaction.ps1",
    "updater/Install.ps1",
    "updater/trust.json",
];

#[derive(Deserialize)]
struct Manifest {
    format: u32,
    product: String,
    arch: String,
    kind: String,
    version: String,
    files: Vec<Member>,
}

#[derive(Deserialize)]
struct Member {
    path: String,
    sha256: String,
}

pub(super) fn sha256(bytes: &[u8]) -> Result<[u8; 32], String> {
    let length = u32::try_from(bytes.len()).map_err(|_| "Updater input exceeds hash limit.")?;
    let mut digest = [0; 32];
    let mut output_length = digest.len() as u32;
    // The OS hashes the input buffer and writes at most output_length bytes.
    let ok = unsafe {
        CryptHashCertificate2(
            w!("SHA256"),
            0,
            ptr::null::<c_void>(),
            bytes.as_ptr(),
            length,
            digest.as_mut_ptr(),
            &mut output_length,
        )
    };
    if ok == 0 || output_length != 32 {
        return Err("Windows could not compute an updater SHA-256 digest.".into());
    }
    Ok(digest)
}

fn parse_sha256(value: &str) -> Result<[u8; 32], String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("The signed updater manifest has an invalid SHA-256 digest.".into());
    }
    let mut digest = [0; 32];
    for (index, octet) in digest.iter_mut().enumerate() {
        *octet = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| "Invalid SHA-256 digest.")?;
    }
    Ok(digest)
}

pub(super) fn inventory(
    data: &[u8],
    expected_version: Option<&str>,
) -> Result<BTreeMap<String, [u8; 32]>, String> {
    let pkg: Manifest = serde_json::from_slice(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data))
        .map_err(|_| "The signed updater manifest is not valid package JSON.")?;
    if pkg.format != 1
        || pkg.product != "RiverSwarm"
        || pkg.arch != "x64"
        || !matches!(pkg.kind.as_str(), "installed" | "portable")
        || pkg.version.is_empty()
        || expected_version.is_some_and(|version| version != pkg.version)
    {
        return Err(
            "The signed updater manifest belongs to a different product, architecture or version."
                .into(),
        );
    }
    let mut found = BTreeMap::new();
    for file in pkg.files {
        // Never open a path supplied by the manifest. Only these fixed bootstrap
        // names can be handed to the Windows script engine.
        if let Some(&name) = BOOTSTRAP
            .iter()
            .find(|name| name.eq_ignore_ascii_case(&file.path))
        {
            if name != file.path
                || found
                    .insert(file.path, parse_sha256(&file.sha256)?)
                    .is_some()
            {
                return Err("The signed updater manifest has an ambiguous helper entry.".into());
            }
        }
    }
    if found.len() != BOOTSTRAP.len() {
        return Err("The signed updater manifest is missing a required helper file.".into());
    }
    Ok(found)
}
