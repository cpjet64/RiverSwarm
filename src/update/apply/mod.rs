//! Windows x64 installation and portable-update transactions.
mod archive;
mod fsops;
mod msi;
mod transaction;

#[cfg(test)]
mod tests;

use std::{cmp::Ordering, fs, path::Path};

use super::{compare_versions, file_sha256};
use riverswarm::update_trust::verify_package;

pub(super) const FILES: [&str; 5] = [
    "riverswarm.exe",
    "updater/riverswarm-update.exe",
    "riverswarm-package.cat",
    "riverswarm-package.json",
    "riverswarm-desktop.exe",
];
const WORK: &str = ".riverswarm-transaction";
const JOURNAL: &str = ".riverswarm-update-journal.json";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Portable,
    Installed,
}

#[derive(Clone, Debug)]
pub struct Package {
    pub kind: Kind,
    pub version: String,
    // Manifest and catalog digests also participate in the atomic file switch.
    hashes: Vec<String>,
}

fn read_verified(root: &Path, expected_version: Option<&str>) -> Result<Package, String> {
    let guard = verify_package(root, expected_version)?;
    let manifest = guard.manifest();
    let kind = match manifest.kind.as_str() {
        "installed" => Kind::Installed,
        "portable" => Kind::Portable,
        _ => return Err("Unknown signed package edition.".into()),
    };
    let hashes = FILES
        .iter()
        .map(|name| file_sha256(&root.join(name)))
        .collect::<Result<_, _>>()?;
    Ok(Package {
        kind,
        version: manifest.version.clone(),
        hashes,
    })
}

pub fn inspect(root: &Path) -> Result<Package, String> {
    let package = read_verified(root, None)?;
    msi::check_registration(root, package.kind == Kind::Installed, &package.version)?;
    Ok(package)
}

fn check_transition(before: &Package, after: &Package) -> Result<(), String> {
    if before.kind != Kind::Portable
        || after.kind != Kind::Portable
        || compare_versions(&after.version, &before.version)? != Ordering::Greater
    {
        return Err("Expected a newer signed portable release.".into());
    }
    Ok(())
}

pub fn install(
    root: &Path,
    asset: &Path,
    expected_current: &str,
    expected_new: &str,
) -> Result<(), String> {
    let _root = fsops::lock_directory(root)?;
    let gate = fsops::package_lock(root)?;
    if fsops::exists(&root.join(WORK))? || fsops::exists(&root.join(JOURNAL))? {
        msi::check_registration(root, false, "")?;
        transaction::recover(root, read_verified)?;
    }
    let current = inspect(root)?;
    if current.version != expected_current
        || compare_versions(expected_new, expected_current)? != Ordering::Greater
    {
        return Err("Installed or accepted version changed. Recheck the release.".into());
    }
    let _directory = fsops::lock_directory(&root.join("updater"))?;
    if current.kind == Kind::Installed {
        // Windows Installer establishes its own maintenance guard and exclusive host check.
        drop(_directory);
        drop(gate);
        drop(_root);
        msi::install(asset, expected_new)?;
        let new = inspect(root)?;
        if new.version != expected_new || new.kind != Kind::Installed {
            return Err(
                "Windows Installer completed but the signed installed release differs.".into(),
            );
        }
        return Ok(());
    }
    stage_portable(root, asset, &current, expected_new)
}

fn stage_portable(
    root: &Path,
    asset: &Path,
    old: &Package,
    expected_new: &str,
) -> Result<(), String> {
    let staging = fsops::with_unique_name(root, ".riverswarm-staging")?;
    fsops::private_dir(&staging)?;
    let work = root.join(WORK);
    let result = (|| {
        let new = staging.join("new");
        let backup = staging.join("old");
        fs::create_dir(&new).map_err(|e| e.to_string())?;
        archive::unpack(asset, &new)?;
        let incoming = read_verified(&new, Some(expected_new))?;
        check_transition(old, &incoming)?;
        fs::create_dir_all(backup.join("updater")).map_err(|e| e.to_string())?;
        for path in FILES {
            fsops::copy_new(&root.join(path), &backup.join(path))?;
        }
        let saved = read_verified(&backup, Some(&old.version))?;
        if saved.hashes != old.hashes {
            return Err("Local installation changed while backing up.".into());
        }
        fsops::write_new(
            &staging.join("intent"),
            &transaction::identity(old, &incoming),
        )?;
        fsops::rename_new(&staging, &work)?;
        Ok(incoming)
    })();
    let incoming = match result {
        Ok(value) => value,
        Err(problem) => {
            transaction::discard_staging(&staging)?;
            return Err(problem);
        }
    };
    transaction::apply_staged(root, old, &incoming, read_verified)
}

pub fn recover(root: &Path) -> Result<(), String> {
    let _root = fsops::lock_directory(root)?;
    let _gate = fsops::package_lock(root)?;
    let _updater = fsops::lock_directory(&root.join("updater"))?;
    msi::check_registration(root, false, "")?;
    transaction::recover(root, read_verified)
}
