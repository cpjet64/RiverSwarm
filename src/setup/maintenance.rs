use super::{
    Action, CACHE, Failure, LINK, OWNED, Result, SESSION, VERSION, WORK, files, platform, shortcut,
    transaction::{self, Journal},
};
use riverswarm::{
    install::Scope,
    package::unpack_resource,
    update_trust::{VerifiedAsset, pin_directory, verify_package, verify_setup},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Locations {
    pub scope: Scope,
    pub root: PathBuf,
    pub link: PathBuf,
}

impl Locations {
    pub fn live(&self, slot: &str) -> PathBuf {
        if slot == LINK {
            self.link.clone()
        } else {
            self.root.join(slot)
        }
    }

    pub fn work(&self) -> PathBuf {
        self.root.join(WORK)
    }
}

pub(super) fn execute(
    scope: Scope,
    action: &Action,
    image: &Path,
    signature: VerifiedAsset,
) -> Result<()> {
    let paths = Locations {
        scope,
        root: scope.directory()?,
        link: scope.shortcut()?,
    };
    if !files::exists(&paths.root)? && action != &Action::Install {
        return Err(Failure::child(1638));
    }
    let root_pin = files::ensure_directory(&paths.root)?;
    let lock_path = paths.root.join(SESSION);
    let created = !files::exists(&lock_path)?;
    let lock = files::exclusive(&lock_path, created)?;
    let outcome = locked(&paths, action, image, signature);
    let removed = action == &Action::Uninstall && outcome.is_ok();
    let clean_failure = created
        && outcome.is_err()
        && !files::exists(&paths.work())?
        && matches!(scope.version(), Ok(None));
    drop(lock);
    if removed || clean_failure {
        files::remove_file(&lock_path)?;
        drop(root_pin);
        files::remove_empty(&paths.root)?;
    }
    outcome
}

fn locked(
    paths: &Locations,
    action: &Action,
    image: &Path,
    signature: VerifiedAsset,
) -> Result<()> {
    let recovering = files::exists(&paths.work())?;
    let link_folder = paths.link.parent().ok_or("Missing Start menu folder.")?;
    let _link_guard = files::ensure_directory(link_folder)?;
    let updater = paths.root.join("updater");
    if recovering {
        let _updater = files::ensure_directory(&updater)?;
        transaction::recover(paths)?;
    }
    let previous = paths.scope.version()?;
    action.check(previous.as_deref(), VERSION)?;
    if previous.is_none() {
        // A zero-length lock alone can survive an interruption before staging.
        // None of the names that would be replaced may already be in use.
        ensure_vacant(paths)?;
    }
    if files::exists(&paths.link)? && !shortcut::owned(paths.scope, &paths.link)? {
        return Err(
            "Another shortcut occupies this Start menu entry. Move it before continuing.".into(),
        );
    }
    if matches!(action, Action::Update { .. }) {
        verify_installed(&paths.root, previous.as_deref())?;
    }
    let made_updater = !files::exists(&updater)?;
    let guard = files::ensure_directory(&updater)?;
    let outcome = stage_and_apply(paths, action, image, signature, previous);
    drop(guard);
    if (outcome.is_ok() && *action == Action::Uninstall) || (made_updater && outcome.is_err()) {
        files::remove_empty(&updater)?;
    }
    outcome
}

pub(super) fn ensure_vacant(paths: &Locations) -> Result<()> {
    for slot in OWNED {
        if files::exists(&paths.live(slot))? {
            return Err(format!(
                "Setup will not overwrite the existing file {}.",
                paths.live(slot).display()
            )
            .into());
        }
    }
    Ok(())
}

pub(super) fn verify_installed(root: &Path, version: Option<&str>) -> Result<()> {
    let inventory = verify_package(root, version)?;
    if inventory.manifest().kind != "installed" {
        return Err("Setup requires the signed installed edition.".into());
    }
    verify_setup(&root.join(CACHE))?;
    Ok(())
}

fn stage_and_apply(
    paths: &Locations,
    action: &Action,
    image: &Path,
    signature: VerifiedAsset,
    previous: Option<String>,
) -> Result<()> {
    let stage = paths.work();
    transaction::begin(&stage)?;
    let prepared = prepare(paths, &stage, action, image, &signature, previous);
    drop(signature);
    let journal = match prepared {
        Ok(record) => record,
        Err(error) => {
            transaction::discard(&stage)?;
            return Err(error);
        }
    };
    transaction::commit(paths, &journal)
}

fn prepare(
    paths: &Locations,
    stage: &Path,
    action: &Action,
    image: &Path,
    signature: &VerifiedAsset,
    previous: Option<String>,
) -> Result<Journal> {
    let _stage = pin_directory(stage)?;
    let new = stage.join("new");
    let old = stage.join("old");
    fs::create_dir(&new)?;
    fs::create_dir(&old)?;
    fs::create_dir(old.join("updater"))?;
    let next = if action == &Action::Uninstall {
        None
    } else {
        unpack_resource(platform::embedded()?, &new)?;
        files::put(image, &new.join(CACHE))?;
        let cache = verify_setup(&new.join(CACHE))?;
        if cache.sha256() != signature.sha256() {
            return Err("The cached setup differs from the signed download.".into());
        }
        verify_installed(&new, Some(VERSION))?;
        shortcut::create(paths.scope, &new.join(LINK))?;
        Some(VERSION.to_owned())
    };
    Journal::snapshot(paths, stage, previous, next)
}
