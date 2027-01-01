use super::{Failure, Result};
use riverswarm::install::Scope;
use semver::Version;
use std::{cmp::Ordering, ffi::OsString};

#[derive(PartialEq, Debug)]
pub(super) enum Action {
    Install,
    Repair,
    Uninstall,
    Update { from: String, expected: String },
}

impl Action {
    pub fn check(&self, previous: Option<&str>, target: &str) -> Result<()> {
        let invalid = || {
            Failure::new(
                1638,
                "This setup does not match the installed or approved version. Check for updates again.",
            )
        };
        let Some(current) = previous else {
            return if *self == Self::Install {
                Ok(())
            } else {
                Err(invalid())
            };
        };
        let before = Version::parse(current).map_err(|_| invalid())?;
        let after = Version::parse(target).map_err(|_| invalid())?;
        let newer = after.cmp_precedence(&before) == Ordering::Greater;
        let valid = match self {
            Self::Install => newer || current == target,
            Self::Repair | Self::Uninstall => current == target,
            Self::Update { from, expected } => newer && from == current && expected == target,
        };
        if valid { Ok(()) } else { Err(invalid()) }
    }

    pub fn elevated_args(&self) -> String {
        // Only fixed switches and previously parsed SemVer identifiers cross UAC.
        let action = match self {
            Self::Install => String::new(),
            Self::Repair => " --repair".into(),
            Self::Uninstall => " --uninstall".into(),
            Self::Update { from, expected } => {
                format!(" --update-from {from} --expected-version {expected}")
            }
        };
        format!("--scope system --quiet --elevated{action}")
    }

    pub fn success(&self) -> &'static str {
        match self {
            Self::Install => "Installation complete. You can open RiverSwarm from the Start menu.",
            Self::Repair => "Repair complete. You can open RiverSwarm from the Start menu.",
            Self::Uninstall => {
                "RiverSwarm was removed. Your settings, local files and VM data are preserved."
            }
            Self::Update { .. } => "RiverSwarm was updated.",
        }
    }
}

#[derive(Debug)]
pub(super) struct Request {
    pub scope: Option<Scope>,
    pub action: Action,
    pub quiet: bool,
    pub elevated: bool,
}

fn version(input: Option<OsString>) -> Result<String> {
    let value = input
        .and_then(|v| v.into_string().ok())
        .ok_or_else(invalid)?;
    if value.len() > 128 || Version::parse(&value).is_err() {
        return Err(invalid());
    }
    Ok(value)
}

fn invalid() -> Failure {
    Failure::new(
        87,
        "Run Setup without arguments to choose who can use RiverSwarm. Unattended setup requires --scope user or --scope system.",
    )
}

impl Request {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let (mut scope, mut quiet, mut elevated) = (None, false, false);
        let (mut action, mut from, mut expected) = (None, None, None);
        while let Some(token) = args.next() {
            match token.to_str() {
                Some("--scope") if scope.is_none() => {
                    scope = Some(match args.next().as_deref().and_then(|v| v.to_str()) {
                        Some("user") => Scope::User,
                        Some("system") => Scope::System,
                        _ => return Err(invalid()),
                    });
                }
                Some("--quiet") if !quiet => quiet = true,
                Some("--elevated") if !elevated => elevated = true,
                Some("--repair") if action.is_none() => action = Some(Action::Repair),
                Some("--uninstall") if action.is_none() => action = Some(Action::Uninstall),
                Some("--update-from") if from.is_none() => from = Some(version(args.next())?),
                Some("--expected-version") if expected.is_none() => {
                    expected = Some(version(args.next())?)
                }
                _ => return Err(invalid()),
            }
        }
        let action = match (action, from, expected) {
            (None, Some(from), Some(expected)) => Action::Update { from, expected },
            (action, None, None) => action.unwrap_or(Action::Install),
            _ => return Err(invalid()),
        };
        if (scope.is_none() && (action != Action::Install || quiet))
            || (elevated && (!quiet || scope != Some(Scope::System)))
        {
            return Err(invalid());
        }
        Ok(Self {
            scope,
            action,
            quiet,
            elevated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Result<Request> {
        Request::parse(raw.split_whitespace().map(OsString::from))
    }

    #[test]
    fn interactive_choice_is_the_default_and_unattended_install_has_no_implicit_scope() {
        assert!(parse("").unwrap().scope.is_none());
        assert_eq!(
            parse("--scope user --quiet").unwrap().scope,
            Some(Scope::User)
        );
        assert_eq!(
            parse("--scope system --uninstall").unwrap().action,
            Action::Uninstall
        );
        for args in [
            "--quiet",
            "--elevated",
            "--repair",
            "--uninstall",
            "--scope user --elevated --quiet",
            "--scope system --path C:\\Other",
            "--scope user --scope system",
            "--scope system --repair --uninstall",
            "--scope user --quiet --quiet",
            "--scope user --expected-version 0.1.0",
            "--scope user --update-from 0.0.9 --expected-version 0.1.0&x",
            "--scope system --repair --update-from 1.0.0 --expected-version 2.0.0",
        ] {
            assert_eq!(parse(args).unwrap_err().code, 87, "{args}");
        }
    }

    #[test]
    fn upgrade_must_be_newer_and_match_both_versions_even_after_elevation() {
        let a = parse("--scope system --update-from 0.1.0-rc.1 --expected-version 0.1.0 --quiet")
            .unwrap()
            .action;
        let child = parse(&a.elevated_args()).unwrap();
        assert_eq!(child.action, a);
        assert!(child.elevated && child.quiet && child.scope == Some(Scope::System));
        assert!(a.check(Some("0.1.0-rc.1"), "0.1.0").is_ok());
        assert!(a.check(None, "0.1.0").is_err());
        assert!(a.check(Some("0.1.0-rc.2"), "0.1.0").is_err());
        assert!(a.check(Some("0.1.0-rc.1"), "0.1.1").is_err());
        assert!(
            Action::Install
                .check(Some("2.0.0+old"), "2.0.0+new")
                .is_err()
        );
        assert!(Action::Install.check(Some("0.1.0"), "0.1.0-rc.1").is_err());
        assert!(
            Action::Install
                .check(Some("1.0.0-rc.9"), "1.0.0-rc.10")
                .is_ok()
        );
        assert!(Action::Repair.check(Some("0.1.0"), "0.1.0").is_ok());
        assert!(Action::Uninstall.check(Some("0.1.1"), "0.1.0").is_err());
    }
}
