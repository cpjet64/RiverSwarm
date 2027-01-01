//! The journal is flushed before any live file changes. Its paths are implicit,
//! so a malformed record cannot direct an elevated setup to some other location.
//! Until the final marker rename, recovery always restores the previous version.
use super::{
    CACHE, COMPLETE, Failure, INTENT, LINK, OWNED, Result, files,
    maintenance::{Locations, verify_installed},
    registration, retire, shortcut,
};
use riverswarm::update_trust::{DirectoryGuard, pin_directory};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

type Hashes = [Option<String>; OWNED.len()];
const PREPARING: &str = "preparing-v1";
const DRAFT: &str = "intent.tmp";

pub(super) fn begin(work: &Path) -> Result<()> {
    fs::create_dir(work)?;
    let _guard = pin_directory(work)?;
    // An atomic directory entry identifies staging even if the machine stops
    // before any of the payload files or the write-ahead record are complete.
    fs::create_dir(work.join(PREPARING))?;
    Ok(())
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    format: u32,
    scope: String,
    previous: Option<String>,
    next: Option<String>,
    old: Hashes,
    new: Hashes,
}

impl Journal {
    pub fn snapshot(
        paths: &Locations,
        stage: &Path,
        previous: Option<String>,
        next: Option<String>,
    ) -> Result<Self> {
        let mut record = Self {
            format: 1,
            scope: paths.scope.as_str().into(),
            previous,
            next,
            old: Default::default(),
            new: Default::default(),
        };
        for (index, slot) in OWNED.iter().enumerate() {
            let live = paths.live(slot);
            let backup = stage.join("old").join(slot);
            if files::exists(&live)? {
                files::put(&live, &backup)?;
                record.old[index] = files::hash(&backup)?;
            }
            record.new[index] = files::hash(&stage.join("new").join(slot))?;
        }
        record.validate(paths)?;
        let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
        files::write_intent(&stage.join(DRAFT), &bytes)?;
        files::rename(&stage.join(DRAFT), &stage.join(INTENT), false)?;
        Ok(record)
    }

    fn validate(&self, paths: &Locations) -> Result<()> {
        if self.format != 1
            || self.scope != paths.scope.as_str()
            || self.previous.is_none() && self.next.is_none()
            || self.previous.is_none() && self.old.iter().any(Option::is_some)
            || self
                .new
                .iter()
                .any(|item| item.is_some() != self.next.is_some())
        {
            return Err("The setup journal does not match this installation.".into());
        }
        for value in [&self.next, &self.previous].into_iter().flatten() {
            if value.len() > 128 || semver::Version::parse(value).is_err() {
                return Err("Invalid version in setup recovery data.".into());
            }
        }
        for hash in self.old.iter().chain(&self.new).flatten() {
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err("Invalid digest in setup recovery data.".into());
            }
        }
        Ok(())
    }

    fn read(paths: &Locations, name: &str) -> Result<Self> {
        let data = files::read_intent(&paths.work().join(name))?;
        let record: Self = serde_json::from_slice(&data)
            .map_err(|_| "Setup could not safely identify this recovery record.")?;
        record.validate(paths)?;
        Ok(record)
    }

    fn check_snapshot(&self, paths: &Locations, hashes: &Hashes) -> Result<()> {
        for (slot, hash) in OWNED.iter().zip(hashes.iter()) {
            if files::hash(&paths.live(slot))? != *hash {
                return Err(
                    format!("The file {slot} does not match the expected installation.").into(),
                );
            }
        }
        Ok(())
    }

    fn apply(&self, paths: &Locations) -> Result<()> {
        self.check_snapshot(paths, &self.old)?;
        check_registration(paths, &self.previous)?;
        for (index, &slot) in OWNED.iter().enumerate() {
            if slot == LINK || slot == CACHE && self.next.is_none() {
                continue;
            }
            self.promote(paths, index)?;
        }
        if let Some(version) = &self.next {
            verify_installed(&paths.root, Some(version))?;
        }
        registration::write(paths.scope, self.next.as_deref())?;
        check_registration(paths, &self.next)?;
        // Always publish a new shortcut, even if Shell serialized identical bytes.
        // A denied move here must roll back *both* the registration and files.
        self.change_link(paths).map_err(|e| Failure::new(5104,
            format!("Cannot update the Start menu shortcut. Setup restored the previous installation.\n{}", e.message)))?;
        if self.next.is_none() {
            let index = OWNED.iter().position(|n| *n == CACHE).unwrap();
            if let Some(expected) = &self.old[index] {
                retire::remove(&paths.live(CACHE), expected)?;
            }
        }
        self.check_snapshot(paths, &self.new)
    }

    fn change_link(&self, paths: &Locations) -> Result<()> {
        let index = OWNED.iter().position(|n| *n == LINK).unwrap();
        self.promote(paths, index)?;
        if self.next.is_some() && !shortcut::owned(paths.scope, &paths.link)? {
            return Err("The new entry does not open the selected installation.".into());
        }
        Ok(())
    }

    fn promote(&self, paths: &Locations, index: usize) -> Result<()> {
        let slot = OWNED[index];
        let live = paths.live(slot);
        let before = &self.old[index];
        let after = &self.new[index];
        if files::hash(&live)? != *before {
            return Err(format!("Another program changed {slot}.").into());
        }
        if before == after && (slot != LINK || after.is_none()) {
            return Ok(());
        }
        if after.is_some() {
            let source = paths.work().join("new").join(slot);
            if files::hash(&source)? != *after {
                return Err("Staged setup files changed before installation.".into());
            }
            publish(slot, &source, &live, before.is_some())
        } else {
            files::remove_file(&live)
        }
    }

    fn restore_files(&self, paths: &Locations) -> Result<()> {
        // A partial restore is retryable. An old file may already have moved home.
        for (index, &slot) in OWNED.iter().enumerate().rev() {
            let live = paths.live(slot);
            let current = files::hash(&live)?;
            if current == self.old[index] {
                continue;
            }
            if current != self.new[index] {
                return Err(format!("Refusing to overwrite a newer or unrelated {slot}.").into());
            }
            if self.old[index].is_none() {
                files::remove_file(&live)?;
            } else {
                let backup = paths.work().join("old").join(slot);
                if files::hash(&backup)? != self.old[index] {
                    return Err(format!("Cannot verify the backup of {slot}.").into());
                }
                publish(slot, &backup, &live, current.is_some())?;
            }
        }
        self.check_snapshot(paths, &self.old)
    }

    fn restore(&self, paths: &Locations) -> Result<()> {
        self.restore_files(paths)?;
        registration::write(paths.scope, self.previous.as_deref())?;
        check_registration(paths, &self.previous)?;
        finish(paths)
    }
}

fn publish(slot: &str, source: &Path, live: &Path, replace: bool) -> Result<()> {
    if slot != LINK {
        return files::rename(source, live, replace);
    }
    // Roaming profiles may put the Start menu on a different local volume.
    // Copy into its pinned parent, then publish with one same-volume rename.
    let parent = live.parent().ok_or("Missing shortcut folder.")?;
    let temporary = parent.join(format!(".riverswarm-{}.tmp", files::tag()?));
    files::put(source, &temporary)?;
    if let Err(error) = files::rename(&temporary, live, replace) {
        files::remove_file(&temporary)?;
        return Err(error);
    }
    Ok(())
}

fn check_registration(paths: &Locations, expected: &Option<String>) -> Result<()> {
    if paths.scope.version()? != *expected {
        return Err("Windows installation registration changed during setup.".into());
    }
    Ok(())
}

fn finish(paths: &Locations) -> Result<()> {
    files::rename(
        &paths.work().join(INTENT),
        &paths.work().join(COMPLETE),
        false,
    )
}

fn pins(work: &Path) -> Result<Vec<DirectoryGuard>> {
    let mut guards = vec![pin_directory(work)?];
    for name in [PREPARING, "new", "old", "new/updater", "old/updater"] {
        let child = work.join(name);
        if files::exists(&child)? {
            guards.push(pin_directory(&child)?);
        }
    }
    Ok(guards)
}

fn recovery_error(error: Failure) -> Failure {
    Failure::new(
        5105,
        format!(
            "Recovery could not finish. Close RiverSwarm and rerun the signed setup.\n{}",
            error.message
        ),
    )
}

pub(super) fn recover(paths: &Locations) -> Result<()> {
    let work = paths.work();
    let guards = pins(&work)?;
    match (
        files::exists(&work.join(INTENT))?,
        files::exists(&work.join(COMPLETE))?,
    ) {
        (true, false) => Journal::read(paths, INTENT)?
            .restore(paths)
            .map_err(recovery_error)?,
        (false, true) => {
            Journal::read(paths, COMPLETE)?;
        }
        (false, false)
            if files::exists(&work.join(PREPARING))?
                || fs::read_dir(&work)?.next().transpose()?.is_none() => {}
        _ => return Err("An unrecognized directory occupies the setup recovery location.".into()),
    }
    drop(guards);
    discard(&work)
}

pub(super) fn commit(paths: &Locations, journal: &Journal) -> Result<()> {
    let work = paths.work();
    let guards = pins(&work)?;
    let result = journal.apply(paths).and_then(|()| finish(paths));
    if result.is_err() {
        journal.restore(paths).map_err(recovery_error)?;
    }
    drop(guards);
    discard(&work)?;
    result
}

pub(super) fn discard(work: &Path) -> Result<()> {
    let guards = pins(work)?;
    for folder in ["old", "new"] {
        for slot in OWNED {
            files::remove_file(&work.join(folder).join(slot))?;
        }
    }
    drop(guards);
    for name in ["new/updater", "old/updater", "new", "old"] {
        files::remove_empty(&work.join(name))?;
    }
    for marker in [DRAFT, INTENT, COMPLETE] {
        files::remove_file(&work.join(marker))?;
    }
    files::remove_empty(&work.join(PREPARING))?;
    fs::remove_dir(work)?;
    Ok(())
}

#[cfg(test)]
#[path = "transaction_tests.rs"]
mod tests;
