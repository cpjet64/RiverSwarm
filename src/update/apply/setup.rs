use super::super::{
    download::VerifiedDownload,
    release::{SETUP_SUFFIX, compare_versions},
};
use riverswarm::install::Scope;
use std::{
    cmp::Ordering,
    ffi::OsString,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

fn system_directory() -> Result<PathBuf, String> {
    let mut path = [0u16; 32768];
    let count = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if count == 0 || count >= path.len() {
        return Err("The Windows system directory is unavailable.".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..count])))
}

fn command(path: &Path, scope: Scope, old: &str, new: &str) -> Result<Command, String> {
    if !path.is_absolute()
        || compare_versions(new, old)? != Ordering::Greater
        || path.file_name().and_then(|name| name.to_str())
            != Some(&format!("RiverSwarm-{new}{SETUP_SUFFIX}"))
    {
        return Err("Expected the verified setup for the approved newer release.".into());
    }
    let mut command = Command::new(path);
    // Supply only the install scope and exact versions. The signed setup derives
    // its destination from Windows and prompts for elevation for system updates.
    command
        .current_dir(system_directory()?)
        .args([
            "--scope",
            scope.as_str(),
            "--update-from",
            old,
            "--expected-version",
            new,
            "--quiet",
        ])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    Updated,
    Cancelled,
}

impl Outcome {
    pub(super) fn version<'a>(&self, current: &'a str, new: &'a str) -> &'a str {
        match self {
            Self::Updated => new,
            Self::Cancelled => current,
        }
    }
}

fn check_exit(code: Option<i32>) -> Result<Outcome, String> {
    match code {
        Some(0) => Ok(Outcome::Updated),
        Some(1223) => Ok(Outcome::Cancelled),
        Some(other) => Err(format!("RiverSwarm setup exited with code {other}.")),
        None => Err("RiverSwarm setup exited without a result.".into()),
    }
}

pub(super) fn launch(
    asset: &VerifiedDownload<'_>,
    scope: Scope,
    old: &str,
    new: &str,
) -> Result<Outcome, String> {
    // The guard stays borrowed until setup and any elevation it requested have finished.
    let status = command(asset.path(), scope, old, new)?
        .status()
        .map_err(|e| format!("Could not run the verified RiverSwarm setup: {e}"))?;
    check_exit(status.code())
}

#[cfg(test)]
mod tests {
    use super::super::Target;
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn installed_updates_retain_the_registered_scope() {
        for scope in [Scope::User, Scope::System] {
            let found = Target::from_registration("installed", Some(scope)).unwrap();
            assert_eq!(found, Target::Installed(scope));
            assert!(found.require_portable().is_err());
            let file = Path::new(r"C:\temporary input\RiverSwarm-1.2.0-windows-x64-setup.exe");
            let plan = command(file, scope, "1.1.0", "1.2.0").unwrap();
            assert_eq!(plan.get_program(), file);
            assert_eq!(
                plan.get_args().collect::<Vec<_>>(),
                [
                    "--scope",
                    scope.as_str(),
                    "--update-from",
                    "1.1.0",
                    "--expected-version",
                    "1.2.0",
                    "--quiet"
                ]
                .map(OsStr::new)
            );
            assert_eq!(
                plan.get_current_dir(),
                Some(system_directory().unwrap().as_path())
            );
        }
    }

    #[test]
    fn rejects_conflicts_and_an_unregistered_installed_copy() {
        assert_eq!(
            Target::from_registration("portable", None),
            Ok(Target::Portable)
        );
        for scope in [Scope::User, Scope::System] {
            assert!(Target::from_registration("portable", Some(scope)).is_err());
        }
        assert!(Target::from_registration("installed", None).is_err());
        assert!(Target::from_registration("unknown", Some(Scope::System)).is_err());
    }

    #[test]
    fn reserved_locations_reject_portable_updates_before_opening_any_lock_for_writing() {
        for scope in [Scope::User, Scope::System] {
            let root = scope.directory().unwrap();
            assert!(Target::identify(&root, "portable", "1.0.0").is_err());
        }
        let ordinary_root = std::env::current_exe().unwrap();
        let directory = ordinary_root.parent().unwrap();
        assert_eq!(
            Target::identify(directory, "portable", "1.0.0"),
            Ok(Target::Portable)
        );
        assert!(Target::identify(directory, "installed", "1.0.0").is_err());
    }

    #[test]
    fn process_plan_refuses_another_version_role_or_relative_program() {
        let canonical = "RiverSwarm-1.2.0-windows-x64-setup.exe";
        let other = [
            canonical.to_owned(),
            format!(r"C:\x\{}", canonical.replace("1.2.0", "1.2.1")),
            format!(r"C:\x\{}", canonical.replace("-setup.exe", ".msi")),
            format!(r"C:\x\{canonical}.cat"),
            format!(r"C:\x\{}", canonical.replace("-setup.exe", "-other.exe")),
        ];
        for path in other {
            assert!(command(Path::new(&path), Scope::User, "1.0.0", "1.2.0").is_err());
        }
        let file = PathBuf::from(r"C:\x").join(canonical);
        for old in ["2.0.0", "1.2.0", "1.2.0+build", "6.invalid"] {
            assert!(command(&file, Scope::System, old, "1.2.0").is_err());
        }
    }

    #[test]
    fn cancellation_reopens_only_the_previous_version() {
        let completed = check_exit(Some(0)).unwrap();
        let cancelled = check_exit(Some(1223)).unwrap();
        assert_eq!(completed.version("0.1.0", "0.1.1"), "0.1.1");
        assert_eq!(cancelled.version("0.1.0", "0.1.1"), "0.1.0");
        assert!(check_exit(Some(1)).unwrap_err().contains('1'));
        assert!(check_exit(Some(3010)).is_err());
        assert!(check_exit(None).is_err());
    }
}
