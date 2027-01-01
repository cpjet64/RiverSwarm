//! Windows x64 installation and portable-update transactions.
mod fsops;
mod setup;
mod transaction;

#[cfg(test)]
mod tests;

use std::{cmp::Ordering, fs, path::Path};

use super::{compare_versions, download::VerifiedDownload, file_sha256};
use riverswarm::install::Scope;
use riverswarm::package as archive;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Portable,
    Installed(Scope),
}

impl Target {
    pub(super) fn identify(root: &Path, kind: &str, version: &str) -> Result<Self, String> {
        Self::from_registration(kind, Scope::registered(root, version)?)
    }

    fn from_registration(kind: &str, registered: Option<Scope>) -> Result<Self, String> {
        match (kind, registered) {
            ("portable", None) => Ok(Self::Portable),
            ("installed", Some(scope)) => Ok(Self::Installed(scope)),
            _ => Err("The signed package edition and registered installation do not agree.".into()),
        }
    }

    pub(super) fn require_portable(self) -> Result<(), String> {
        if self != Self::Portable {
            return Err("Only an unregistered portable copy can recover portable files.".into());
        }
        Ok(())
    }

    fn verify(self, root: &Path, version: &str) -> Result<(), String> {
        let guard = verify_package(root, Some(version))?;
        if Self::identify(root, &guard.manifest().kind, version)? != self {
            return Err("The installation scope changed. Check for the update again.".into());
        }
        Ok(())
    }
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

pub(super) fn install(
    root: &Path,
    target: Target,
    asset: &VerifiedDownload<'_>,
    expected_current: &str,
    expected_new: &str,
) -> Result<(), String> {
    if compare_versions(expected_new, expected_current)? != Ordering::Greater {
        return Err("The approved release must advance the installed version.".into());
    }
    if let Target::Installed(scope) = target {
        // Setup reacquires the installer's maintenance lock and performs its own
        // registration check in the correct user or elevated system context.
        target.verify(root, expected_current)?;
        let outcome = setup::launch(asset, scope, expected_current, expected_new)?;
        // A canceled administrator prompt leaves the old installation in place.
        // Verify its original scope and version before allowing the desktop to reopen.
        return target.verify(root, outcome.version(expected_current, expected_new));
    }
    let _root = fsops::lock_directory(root)?;
    Target::identify(root, "portable", expected_current)?.require_portable()?;
    let _gate = fsops::package_lock(root)?;
    let _directory = fsops::lock_directory(&root.join("updater"))?;
    if fsops::exists(&root.join(WORK))? || fsops::exists(&root.join(JOURNAL))? {
        transaction::recover(root, read_verified)?;
    }
    let current = read_verified(root, Some(expected_current))?;
    if current.kind != Kind::Portable {
        return Err("Expected a signed portable installation.".into());
    }
    stage_portable(root, asset.path(), &current, expected_new)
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

pub(super) fn recover(root: &Path, staged_version: &str) -> Result<(), String> {
    let _root = fsops::lock_directory(root)?;
    Target::identify(root, "portable", staged_version)?.require_portable()?;
    let _gate = fsops::package_lock(root)?;
    let _updater = fsops::lock_directory(&root.join("updater"))?;
    transaction::recover(root, read_verified)
}
