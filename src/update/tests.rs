use super::{
    arguments::{Action, Request},
    release::{compare_versions, offer},
};
use serde_json::{Value, json};
use std::{cmp::Ordering, ffi::OsString};

fn metadata(v: &str) -> Value {
    let names = ["-setup.exe", "-setup.exe.cat", ".zip", ".zip.cat"];
    let assets:Vec<_>=names.iter().map(|suffix|{
        let name=format!("RiverSwarm-{v}-windows-x64{suffix}");
        json!({"name":name,"size":100,"state":"uploaded","digest":format!("sha256:{}","b".repeat(64)),
            "browser_download_url":format!("https://github.com/cpjet64/RiverSwarm/releases/download/v{v}/{name}")})
    }).collect();
    json!({"tag_name":format!("v{v}"),"draft":false,"prerelease":false,"body":"Changes\n\n• USB storage","assets":assets})
}

#[test]
fn stable_feed_uses_strict_semver_with_build_ignored() {
    assert_eq!(
        compare_versions("1.0.0-rc.10", "1.0.0-rc.2"),
        Ok(Ordering::Greater)
    );
    assert_eq!(compare_versions("1.0.0+x", "1.0.0+y"), Ok(Ordering::Equal));
    for v in [
        "1.2",
        "01.2.3",
        "1.2.3-alpha.01",
        "1.2.3-",
        "v1.2.3",
        "1.2.3.0",
    ] {
        assert!(compare_versions(v, "0.1.0").is_err(), "{v}");
    }
}

#[test]
fn release_preserves_changelog_and_selects_matching_flavor() {
    let json = serde_json::to_vec(&metadata("1.10.0")).unwrap();
    let found = offer(Some(&json), "1.2.0").unwrap().unwrap();
    assert_eq!(found.version, "1.10.0");
    assert_eq!(found.notes, "Changes\n\n• USB storage");
    assert_eq!(
        found.installed.package.name,
        "RiverSwarm-1.10.0-windows-x64-setup.exe"
    );
    assert_eq!(
        found.installed.catalog.name,
        "RiverSwarm-1.10.0-windows-x64-setup.exe.cat"
    );
    assert_eq!(
        found.portable.package.name,
        "RiverSwarm-1.10.0-windows-x64.zip"
    );
    assert_eq!(
        found.portable.catalog.name,
        "RiverSwarm-1.10.0-windows-x64.zip.cat"
    );
}

#[test]
fn no_stable_release_is_different_from_invalid_metadata() {
    assert!(offer(None, "0.1.0").unwrap().is_none());
    assert!(offer(Some(b"broken"), "0.1.0").is_err());
    for (tag, flag, value) in [
        ("0.1.0", "prerelease", true),
        ("0.1.0", "draft", true),
        ("0.1.0-rc.1", "prerelease", false),
    ] {
        let mut r = metadata(tag);
        r[flag] = value.into();
        assert!(
            offer(Some(&serde_json::to_vec(&r).unwrap()), "0.0.1")
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn duplicate_foreign_unbounded_and_incomplete_assets_are_rejected() {
    for kind in ["duplicate", "host", "size", "catalog", "digest", "notes"] {
        let mut r = metadata("0.2.0");
        match kind {
            "duplicate" => {
                let copy = r["assets"][0].clone();
                r["assets"].as_array_mut().unwrap().push(copy);
            }
            "host" => r["assets"][0]["browser_download_url"] = "https://example.org/asset".into(),
            "size" => r["assets"][0]["size"] = (2u64 << 30).into(),
            "catalog" => {
                r["assets"].as_array_mut().unwrap().pop();
            }
            "digest" => r["assets"][0]["digest"] = Value::Null,
            _ => r["body"] = "bad\u{0}notes".into(),
        }
        assert!(
            offer(Some(&serde_json::to_vec(&r).unwrap()), "0.1.0").is_err(),
            "{kind}"
        );
    }
}

fn request(flags: &[&str]) -> Result<Request, String> {
    Request::parse(flags.iter().map(OsString::from))
}

#[test]
fn apply_requires_strictly_newer_version_and_desktop_handoff() {
    let mut args = vec![
        "-Action",
        "Apply",
        "-CurrentVersion",
        "0.1.0",
        "-ExpectedVersion",
        "0.2.0",
        "-WaitPid",
        "42",
        "-ReadyEvent",
        "Local\\RiverSwarm.Update.0123456789abcdef0123456789abcdef",
    ];
    assert!(matches!(
        request(&args).unwrap().action,
        Action::Apply { .. }
    ));
    args[5] = "0.1.0+build";
    assert!(request(&args).is_err());
    args[5] = "0.2.0";
    args[9] = "Global\\some-event";
    assert!(request(&args).is_err());
    args.truncate(6);
    assert!(request(&args).is_err());
}

#[test]
fn check_rejects_repeated_args_and_unapproved_network_overrides() {
    let check = ["-CurrentVersion", "0.1.0", "-Action", "Check"];
    assert!(matches!(request(&check).unwrap().action, Action::Check));
    for extra in [
        ["-Action", "Recover"],
        ["-Server", "https://localhost"],
        ["-WaitPid", "42"],
    ] {
        let args: Vec<_> = check.into_iter().chain(extra).collect();
        assert!(request(&args).is_err());
    }
}
