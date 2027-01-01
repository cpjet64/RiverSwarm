//! Verify the exact Windows release payload before launching, extracting or promoting it.
//! Keep the returned guard alive while a consumer opens the verified files.

mod catalog;
mod digest;
mod executable;
mod locks;
mod manifest;
#[cfg(test)]
mod tests;

use locks::HeldFiles;
pub use manifest::{PackageFile, PackageManifest};
use manifest::{UPDATER, inventory, parse_sha256};
use std::path::{Path, PathBuf};

const MANIFEST: &str = "riverswarm-package.json";
const CATALOG: &str = "riverswarm-package.cat";
const CAT_LIMIT: usize = 4 * 1024 * 1024;
const ASSET_LIMIT: usize = 2 * 1024 * 1024 * 1024 - 1;

pub struct VerifiedPackage {
    entry: PathBuf,
    manifest: PackageManifest,
    _held: HeldFiles,
}

impl VerifiedPackage {
    pub fn entry(&self) -> &Path {
        &self.entry
    }
    pub fn manifest(&self) -> &PackageManifest {
        &self.manifest
    }
}

pub struct VerifiedAsset {
    digest: [u8; 32],
    _held: HeldFiles,
}

/// Pins a plain local directory and its ancestors against rename or deletion.
#[must_use]
pub struct DirectoryGuard {
    _held: HeldFiles,
}

pub fn pin_directory(path: &Path) -> Result<DirectoryGuard, String> {
    Ok(DirectoryGuard {
        _held: HeldFiles::lock_root(path)?,
    })
}

impl VerifiedAsset {
    pub fn sha256(&self) -> &[u8; 32] {
        &self.digest
    }
}

/// Authenticate the package containing this build before launching its native updater.
pub fn verify(root: &Path) -> Result<VerifiedPackage, String> {
    verify_package(root, Some(env!("CARGO_PKG_VERSION")))
}

/// Recovery may need the full verified staged package from a different application version.
pub fn verify_recovery(root: &Path) -> Result<VerifiedPackage, String> {
    verify_package(&root.join(".riverswarm-transaction").join("new"), None)
}

/// Verify the signed manifest, hashes of all three images and each native publisher.
pub fn verify_package(
    root: &Path,
    expected_version: Option<&str>,
) -> Result<VerifiedPackage, String> {
    let mut held = HeldFiles::lock_root(root)?;
    held.hold_directory(&root.join("updater"))?;
    let cat = root.join(CATALOG);
    let meta = held.hold_file(&root.join(MANIFEST), 1024 * 1024)?;
    held.lock_file(&cat, CAT_LIMIT)?;
    catalog::verify_member(&cat, &digest::sha256(meta.as_slice())?, MANIFEST)?;
    let manifest = inventory(&meta, expected_version)?;
    for file in &manifest.files {
        let path = root.join(&file.path);
        hold_matching_file(&mut held, &path, &parse_sha256(&file.sha256)?)?;
        catalog::verify_image(&path)?;
    }
    Ok(VerifiedPackage {
        entry: root.join(UPDATER),
        manifest,
        _held: held,
    })
}

fn hold_matching_file(
    held: &mut HeldFiles,
    path: &Path,
    expected: &[u8; 32],
) -> Result<(), String> {
    if held.hold_digest(path, ASSET_LIMIT)? != *expected {
        return Err(format!(
            "Package image {} differs from its signed manifest.",
            path.display()
        ));
    }
    Ok(())
}

/// Verify a local setup EXE under its current name. Keep the guard while copying
/// or starting the image. Compare whole-file digests when rechecking a copy.
pub fn verify_setup(image: &Path) -> Result<VerifiedAsset, String> {
    let parent = image.parent().ok_or("Missing setup directory.")?;
    let mut held = HeldFiles::lock_file_parent(parent)?;
    let digest = executable::verified_digest(&mut held, image)?;
    Ok(VerifiedAsset {
        digest,
        _held: held,
    })
}

/// Authenticate an exact setup EXE or portable ZIP and its sibling SHA-256 catalog. Both
/// filenames must match the stable release asset names selected by the caller.
pub fn verify_asset(
    file: &Path,
    cat: &Path,
    expected_basename: &str,
) -> Result<VerifiedAsset, String> {
    let setup = is_setup_release(expected_basename)?;
    let parent = file.parent().ok_or("Missing release asset directory.")?;
    let cat_name = format!("{expected_basename}.cat");
    if file.file_name().and_then(|n| n.to_str()) != Some(expected_basename)
        || cat.parent() != Some(parent)
        || cat.file_name().and_then(|n| n.to_str()) != Some(cat_name.as_str())
    {
        return Err("The downloaded files do not have the expected release names.".into());
    }
    let mut held = HeldFiles::lock_root(parent)?;
    held.lock_file(cat, CAT_LIMIT)?;
    let digest = if setup {
        let raw = executable::verified_digest(&mut held, file)?;
        let record = executable::hash_record_digest(&raw)?;
        catalog::verify_member(cat, &record, &format!("{expected_basename}.sha256"))?;
        raw
    } else {
        let raw = held.hold_digest(file, ASSET_LIMIT)?;
        catalog::verify_member(cat, &raw, expected_basename)?;
        raw
    };
    Ok(VerifiedAsset {
        digest,
        _held: held,
    })
}

fn is_setup_release(name: &str) -> Result<bool, String> {
    let raw = name
        .strip_prefix("RiverSwarm-")
        .ok_or("Unexpected RiverSwarm release asset name.")?;
    let (version, setup) = if let Some(version) = raw.strip_suffix("-windows-x64-setup.exe") {
        (version, true)
    } else {
        (
            raw.strip_suffix("-windows-x64.zip")
                .ok_or("Unexpected release asset format.")?,
            false,
        )
    };
    semver::Version::parse(version).map_err(|_| "Invalid RiverSwarm release version.")?;
    Ok(setup)
}
