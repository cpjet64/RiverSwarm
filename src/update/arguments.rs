use std::{collections::BTreeMap, ffi::OsString};

pub struct Parent {
    pub pid: u32,
    pub event: String,
}
pub enum Action {
    Check,
    Apply { expected: String, parent: Parent },
    Recover(Parent),
}
pub struct Request {
    pub action: Action,
    pub current: String,
}

impl Request {
    pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        let mut args = args.map(|s| s.into_string().map_err(|_| "Invalid update argument."));
        while let Some(key) = args.next() {
            let key = key?;
            if !matches!(
                key.as_str(),
                "-Action" | "-CurrentVersion" | "-ExpectedVersion" | "-WaitPid" | "-ReadyEvent"
            ) {
                return Err("Unknown update argument.".into());
            }
            let value = args.next().ok_or("Missing update argument value.")??;
            if values.insert(key, value).is_some() {
                return Err("Repeated update argument.".into());
            }
        }
        let action = values.remove("-Action").ok_or("Missing update action.")?;
        let current = values
            .remove("-CurrentVersion")
            .ok_or("Missing current version.")?;
        super::release::parse_version(&current)?;
        let action = match action.as_str() {
            "Check" => Action::Check,
            "Apply" | "Recover" => {
                let pid = values
                    .remove("-WaitPid")
                    .and_then(|p| p.parse::<u32>().ok())
                    .filter(|p| *p > 0)
                    .ok_or("Missing or invalid desktop PID.")?;
                let event = values
                    .remove("-ReadyEvent")
                    .ok_or("Missing desktop handoff event.")?;
                let suffix = event
                    .strip_prefix("Local\\RiverSwarm.Update.")
                    .ok_or("Invalid desktop handoff event.")?;
                if suffix.len() != 32
                    || !suffix
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    return Err("Invalid desktop handoff event.".into());
                }
                let parent = Parent { pid, event };
                if action == "Recover" {
                    Action::Recover(parent)
                } else {
                    let expected = values
                        .remove("-ExpectedVersion")
                        .ok_or("Missing approved version.")?;
                    if super::release::compare_versions(&expected, &current)?
                        != std::cmp::Ordering::Greater
                    {
                        return Err("An update must advance the installed version.".into());
                    }
                    Action::Apply { expected, parent }
                }
            }
            _ => return Err("Unknown update action.".into()),
        };
        if !values.is_empty() {
            return Err("Arguments do not match the requested update action.".into());
        }
        Ok(Self { action, current })
    }
}
