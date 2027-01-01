use std::{fs, io, path::Path};

use super::{FILES, JOURNAL, Package, WORK, check_transition, file_sha256, fsops};

type Verify = fn(&Path, Option<&str>) -> Result<Package, String>;

pub(super) fn identity(old: &Package, new: &Package) -> String {
    // Only fixed digests, never paths, are interpreted from the journal.
    format!(
        r#"{{"format":1,"old":"{}","new":"{}"}}"#,
        old.hashes[3], new.hashes[3]
    )
}

fn remove_file(path: &Path) -> Result<(), String> {
    fsops::plain(path)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn remove_dir(path: &Path) -> Result<(), String> {
    fsops::plain(path)?;
    match fs::remove_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn discard_staging(staging: &Path) -> Result<(), String> {
    // The extractor only creates the five fixed package files. An unexpected object is retained.
    for name in ["old", "new"] {
        let root = staging.join(name);
        for relative in FILES {
            remove_file(&root.join(relative))?;
        }
        remove_dir(&root.join("updater"))?;
        remove_dir(&root)?;
    }
    for name in ["intent", "committed", "commit-pending", "receipt"] {
        remove_file(&staging.join(name))?;
    }
    remove_dir(staging)
}

fn retain_unknown(root: &Path, file: &Path) -> Result<(), String> {
    let kept = fsops::with_unique_name(root, ".riverswarm-preserved")?;
    fsops::rename_new(file, &kept)?;
    eprintln!(
        "Preserved interrupted transaction data in {}",
        kept.display()
    );
    Ok(())
}

fn tidy_slot(root: &Path, slot: &Path, old: &str, new: &str) -> Result<(), String> {
    if !fsops::exists(slot)? {
        return Ok(());
    }
    let actual = file_sha256(slot)?;
    if actual == old || actual == new {
        remove_file(slot)
    } else {
        retain_unknown(root, slot)
    }
}

fn move_payload(root: &Path, from: &str, desired: &Package, other: &Package) -> Result<(), String> {
    let work = root.join(WORK);
    for (i, relative) in FILES.iter().enumerate() {
        let live = root.join(relative);
        let input = work.join(format!("slot-{i}.next"));
        let previous = work.join(format!("slot-{i}.previous"));
        let wanted = &desired.hashes[i];
        let alternate = &other.hashes[i];
        tidy_slot(root, &input, wanted, alternate)?;
        // ReplaceFile can report an error after moving the old file to its backup.
        if !fsops::exists(&live)? && fsops::exists(&previous)? {
            if [wanted, alternate].contains(&&file_sha256(&previous)?) {
                fsops::rename_new(&previous, &live)?;
            } else {
                return Err(format!("Unexpected backup retained for {relative}."));
            }
        }
        tidy_slot(root, &previous, wanted, alternate)?;
        let actual = file_sha256(&live)?;
        if actual == *wanted {
            continue;
        }
        if actual != *alternate {
            return Err(format!("Locally modified file retained: {relative}"));
        }
        fsops::copy_new(&work.join(from).join(relative), &input)?;
        if file_sha256(&input)? != *wanted {
            return Err("Staged file changed.".into());
        }
        fsops::replace(&live, &input, &previous)?;
        if file_sha256(&previous)? != actual {
            return Err(format!(
                "Concurrent file change retained in {}",
                previous.display()
            ));
        }
        remove_file(&previous)?;
    }
    Ok(())
}

fn finish(root: &Path) -> Result<(), String> {
    let work = root.join(WORK);
    if fsops::exists(&root.join(JOURNAL))? {
        fsops::rename_new(&root.join(JOURNAL), &work.join("receipt"))?;
    }
    // Detach before cleaning up so a loss of power during deletion leaves a runnable package.
    let retired = fsops::with_unique_name(root, ".riverswarm-cleanup")?;
    fsops::rename_new(&work, &retired)?;
    discard_staging(&retired)
}

fn check_known_files(root: &Path, old: &Package, new: &Package) -> Result<(), String> {
    let work = root.join(WORK);
    for (i, path) in FILES.iter().enumerate() {
        let live = root.join(path);
        let known = [&old.hashes[i], &new.hashes[i]];
        if fsops::exists(&live)? {
            if known.contains(&&file_sha256(&live)?) {
                continue;
            }
        } else {
            let backup = work.join(format!("slot-{i}.previous"));
            if fsops::exists(&backup)? && known.contains(&&file_sha256(&backup)?) {
                continue;
            }
        }
        return Err(format!(
            "Live payload changed or missing during update: {path}. Backups retained."
        ));
    }
    Ok(())
}

pub(super) fn recover(root: &Path, verify: Verify) -> Result<(), String> {
    let work = root.join(WORK);
    let journal = root.join(JOURNAL);
    if !fsops::exists(&work)? && !fsops::exists(&journal)? {
        return Ok(());
    }
    let old = verify(&work.join("old"), None)?;
    let new = verify(&work.join("new"), None)?;
    check_transition(&old, &new)?;
    let expected = identity(&old, &new);
    let visible = fsops::exists(&journal)?;
    let committed = fsops::exists(&work.join("committed"))?;
    if committed && fsops::read_record(&work.join("committed"))? != expected {
        return Err("Corrupt commit record, backups retained.".into());
    }
    let desired = if committed { &new } else { &old };
    if visible {
        if fsops::read_record(&journal)? != expected {
            return Err("Unexpected update journal, backups retained.".into());
        }
        check_known_files(root, &old, &new)?;
        if committed {
            move_payload(root, "new", &new, &old)?;
        } else {
            move_payload(root, "old", &old, &new)?;
        }
    } else {
        let record = if fsops::exists(&work.join("receipt"))? {
            "receipt"
        } else {
            "intent"
        };
        if fsops::read_record(&work.join(record))? != expected {
            return Err("Unrecognized transaction directory retained.".into());
        }
    }
    let actual = verify(root, Some(&desired.version))?;
    if actual.hashes != desired.hashes {
        return Err("Recovery validation failed.".into());
    }
    finish(root)
}

pub(super) fn apply_staged(
    root: &Path,
    old: &Package,
    new: &Package,
    verify: Verify,
) -> Result<(), String> {
    let work = root.join(WORK);
    let record = identity(old, new);
    fsops::rename_new(&work.join("intent"), &root.join(JOURNAL))?;
    let result = (|| {
        move_payload(root, "new", new, old)?;
        let actual = verify(root, Some(&new.version))?;
        if actual.hashes != new.hashes {
            return Err("Update validation failed.".into());
        }
        fsops::write_new(&work.join("commit-pending"), &record)?;
        fsops::rename_new(&work.join("commit-pending"), &work.join("committed"))
    })();
    match (result, recover(root, verify)) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(format!("Update rolled back: {error}")),
        (result, Err(error)) => Err(format!("Update requires recovery ({result:?}): {error}")),
    }
}
