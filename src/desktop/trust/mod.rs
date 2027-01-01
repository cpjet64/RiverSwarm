//! Authenticate and hold the exact updater scripts before starting PowerShell.
//! The caller keeps this guard until the child has finished reading the scripts.

mod locks;
mod manifest;

use std::path::{Path, PathBuf};

use locks::{HeldFiles, recovery_tree};
use manifest::{BOOTSTRAP, inventory, sha256};

pub(super) struct VerifiedUpdater {
    entry: PathBuf,
    _held: HeldFiles,
}

impl VerifiedUpdater {
    pub(super) fn entry(&self) -> &Path {
        &self.entry
    }
}

pub(super) fn verify(root: &Path) -> Result<VerifiedUpdater, String> {
    authenticate(root, false)
}

pub(super) fn verify_recovery(root: &Path) -> Result<VerifiedUpdater, String> {
    authenticate(root, true)
}

fn authenticate(root: &Path, recovery: bool) -> Result<VerifiedUpdater, String> {
    let mut held = HeldFiles::lock_root(root)?;
    let package = if recovery {
        recovery_tree(&mut held, root)?
    } else {
        root.to_path_buf()
    };
    held.hold_directory(&package.join("updater"))?;
    let cat = package.join("riverswarm-package.cat");
    let meta = held.hold_file(&package.join("riverswarm-package.json"), 1024 * 1024)?;
    held.hold_file(&cat, 4 * 1024 * 1024)?;
    verify_catalog(&cat, &sha256(&meta)?)?;
    let expected = inventory(&meta, (!recovery).then_some(env!("CARGO_PKG_VERSION")))?;
    for &name in BOOTSTRAP {
        let bytes = held.hold_file(&package.join(name), 1024 * 1024)?;
        if sha256(&bytes)? != expected[name] {
            return Err(format!(
                "The updater file {name} differs from its signed RiverSwarm manifest."
            ));
        }
    }
    Ok(VerifiedUpdater {
        entry: package.join("updater/Update.ps1"),
        _held: held,
    })
}

// Keep development builds fail-closed until the native catalog verifier is linked.
fn verify_catalog(_path: &Path, _manifest_digest: &[u8; 32]) -> Result<(), String> {
    Err("This development build cannot authenticate a Windows updater catalog.".into())
}
