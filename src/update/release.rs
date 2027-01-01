use semver::Version;
use serde::Deserialize;
use std::cmp::Ordering;

pub const MAX_SOFTWARE: u64 = 1024 * 1024 * 1024;
pub const MAX_CATALOG: u64 = 8 * 1024 * 1024;
const MAX_NOTES: usize = 96 * 1024;
pub(super) const SETUP_SUFFIX: &str = "-windows-x64-setup.exe";
const PORTABLE_SUFFIX: &str = "-windows-x64.zip";

pub(super) fn asset_version(name: &str) -> Option<&str> {
    let base = name
        .strip_suffix(".cat")
        .unwrap_or(name)
        .strip_prefix("RiverSwarm-")?;
    let version = base
        .strip_suffix(SETUP_SUFFIX)
        .or_else(|| base.strip_suffix(PORTABLE_SUFFIX))?;
    parse_version(version).ok()?;
    Some(version)
}

pub fn parse_version(raw: &str) -> Result<Version, String> {
    if raw.len() > 128 {
        return Err("Release version is too long.".into());
    }
    Version::parse(raw).map_err(|_| "Invalid semantic version.".into())
}

pub fn compare_versions(left: &str, right: &str) -> Result<Ordering, String> {
    Ok(parse_version(left)?.cmp_precedence(&parse_version(right)?))
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    body: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    pub size: u64,
    pub digest: Option<String>,
    pub state: String,
}

pub struct Pair {
    pub package: Asset,
    pub catalog: Asset,
}

pub struct Release {
    pub version: String,
    pub notes: String,
    pub installed: Pair,
    pub portable: Pair,
}

fn release_url(version: &str, name: &str) -> String {
    format!("https://github.com/cpjet64/RiverSwarm/releases/download/v{version}/{name}")
}

fn validate_asset(
    assets: &[Asset],
    version: &str,
    name: &str,
    limit: u64,
) -> Result<Asset, String> {
    let mut matches = assets.iter().filter(|a| a.name == name);
    let a = matches
        .next()
        .ok_or_else(|| format!("Missing release asset {name}."))?;
    let expected = release_url(version, name);
    if matches.next().is_some()
        || a.state != "uploaded"
        || a.size == 0
        || a.size > limit
        || a.url.replace("%2B", "+").replace("%2b", "+") != expected
    {
        return Err(format!("Invalid release asset {name}."));
    }
    let hex = a
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .unwrap_or("");
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(format!("Missing or invalid SHA-256 for {name}."));
    }
    Ok(a.clone())
}

fn pair(assets: &[Asset], version: &str, suffix: &str) -> Result<Pair, String> {
    let name = format!("RiverSwarm-{version}{suffix}");
    Ok(Pair {
        package: validate_asset(assets, version, &name, MAX_SOFTWARE)?,
        catalog: validate_asset(assets, version, &format!("{name}.cat"), MAX_CATALOG)?,
    })
}

pub fn offer(response: Option<&[u8]>, current: &str) -> Result<Option<Release>, String> {
    let current = parse_version(current)?;
    let Some(bytes) = response else {
        return Ok(None);
    };
    if bytes.len() > 512 * 1024 {
        return Err("GitHub release metadata is too large.".into());
    }
    let metadata: Metadata =
        serde_json::from_slice(bytes).map_err(|_| "GitHub returned invalid release metadata.")?;
    let version = metadata
        .tag_name
        .strip_prefix('v')
        .ok_or("Expected a v-prefixed release tag.")?;
    let parsed = parse_version(version)?;
    if metadata.draft
        || metadata.prerelease
        || !parsed.pre.is_empty()
        || parsed.cmp_precedence(&current) != Ordering::Greater
    {
        return Ok(None);
    }
    if metadata.body.trim().is_empty()
        || metadata.body.len() > MAX_NOTES
        || metadata
            .body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err("Release notes are missing or invalid.".into());
    }
    Ok(Some(Release {
        version: version.into(),
        notes: metadata.body,
        installed: pair(&metadata.assets, version, SETUP_SUFFIX)?,
        portable: pair(&metadata.assets, version, PORTABLE_SUFFIX)?,
    }))
}
