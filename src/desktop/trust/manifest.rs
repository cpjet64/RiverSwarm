use serde::Deserialize;
use std::collections::BTreeSet;

pub(super) const UPDATER: &str = "updater/riverswarm-update.exe";
pub(super) const PAYLOAD: [&str; 3] = ["riverswarm.exe", "riverswarm-desktop.exe", UPDATER];

#[derive(Deserialize, Debug)]
pub struct PackageManifest {
    format: u32,
    product: String,
    project_id: u64,
    arch: String,
    pub kind: String,
    pub version: String,
    pub source_commit: String,
    pub files: Vec<PackageFile>,
}

#[derive(Deserialize, Debug)]
pub struct PackageFile {
    pub path: String,
    pub sha256: String,
}

pub(super) fn parse_sha256(value: &str) -> Result<[u8; 32], String> {
    if !lower_hex(value, 64) {
        return Err("Invalid SHA-256 in signed package manifest.".into());
    }
    let mut digest = [0; 32];
    for (index, octet) in digest.iter_mut().enumerate() {
        *octet = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| "Invalid SHA-256 digest.")?;
    }
    Ok(digest)
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn inventory(
    data: &[u8],
    expected_version: Option<&str>,
) -> Result<PackageManifest, String> {
    let pkg: PackageManifest =
        serde_json::from_slice(data).map_err(|_| "Invalid signed RiverSwarm package JSON.")?;
    if pkg.format != 1
        || pkg.project_id != 337
        || pkg.product != "RiverSwarm"
        || pkg.arch != "x64"
        || !matches!(pkg.kind.as_str(), "installed" | "portable")
        || !lower_hex(&pkg.source_commit, 40)
        || semver::Version::parse(&pkg.version).is_err()
        || expected_version.is_some_and(|v| v != pkg.version)
    {
        return Err("Unexpected identity, version, or source in signed RiverSwarm package.".into());
    }
    let names: BTreeSet<_> = pkg.files.iter().map(|f| f.path.as_str()).collect();
    if pkg.files.len() != PAYLOAD.len() || names != BTreeSet::from(PAYLOAD) {
        return Err("Unexpected, missing or duplicate file in signed RiverSwarm package.".into());
    }
    for entry in &pkg.files {
        parse_sha256(&entry.sha256)?;
    }
    Ok(pkg)
}
