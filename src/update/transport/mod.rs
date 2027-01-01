//! Anonymous HTTPS transport for public RiverSwarm stable releases and Windows assets.
#![cfg(windows)]

use std::fs::File;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;
mod winhttp;

const API_HOST: &str = "api.github.com";
const LATEST: &str = "/repos/cpjet64/RiverSwarm/releases/latest";
const ORIGIN: &str = "https://github.com/cpjet64/RiverSwarm/releases/download/";
const ASSET_PATH: &str = "/github-production-release-asset/1520376914/";
const CDN: &str = "https://release-assets.githubusercontent.com";
const FEED_LIMIT: u64 = 512 * 1024;
const ASSET_LIMIT: u64 = 2 * 1024 * 1024 * 1024 - 1;

fn original_path(url: &str) -> Result<&str, String> {
    let invalid = || "Invalid RiverSwarm release asset URL.".to_owned();
    let rest = url.strip_prefix(ORIGIN).ok_or_else(invalid)?;
    let (tag, name) = rest.split_once('/').ok_or_else(invalid)?;
    // GitHub may percent-encode the '+' in SemVer build metadata.
    let decode_plus = |s: &str| s.replace("%2B", "+").replace("%2b", "+");
    let tag = decode_plus(tag);
    let version = tag.strip_prefix('v').ok_or_else(invalid)?;
    if version.is_empty()
        || version.len() > 128
        || !version.as_bytes()[0].is_ascii_digit()
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
    {
        return Err(invalid());
    }
    let stem = format!("RiverSwarm-{version}-windows-x64.");
    let name = decode_plus(name);
    if !matches!(
        name.strip_prefix(&stem),
        Some("msi" | "zip" | "msi.cat" | "zip.cat")
    ) {
        return Err(invalid());
    }
    Ok(&url["https://github.com".len()..])
}

fn cdn_path(url: &str) -> Result<&str, String> {
    let invalid = || "GitHub returned an unexpected release asset redirect.".to_owned();
    if url.len() > 16_384
        || !url.bytes().all(|c| c.is_ascii_graphic())
        || url.contains(['\\', '#', '"', '<', '>'])
    {
        return Err(invalid());
    }
    let path = url.strip_prefix(CDN).ok_or_else(invalid)?;
    let object = path
        .split('?')
        .next()
        .unwrap_or("")
        .strip_prefix(ASSET_PATH)
        .ok_or_else(invalid)?;
    // Only a single GitHub object in this repository's release-assets bucket.
    if object.is_empty()
        || !object
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err(invalid());
    }
    Ok(path)
}

fn copy_body(
    mut input: impl Read,
    output: &mut impl Write,
    max: u64,
    length: Option<u64>,
    deadline: Instant,
) -> Result<u64, String> {
    if length.is_some_and(|size| size > max) {
        return Err("Update response exceeds its size limit.".into());
    }
    let mut buffer = [0u8; 32 * 1024];
    let mut count = 0u64;
    loop {
        if Instant::now() >= deadline {
            return Err("Update download timed out.".into());
        }
        let got = input
            .read(&mut buffer)
            .map_err(|e| format!("Could not read update data: {e}"))?;
        if got == 0 {
            break;
        }
        count += got as u64;
        if count > max || length.is_some_and(|size| count > size) {
            return Err("Update response exceeds its declared size or limit.".into());
        }
        output
            .write_all(&buffer[..got])
            .map_err(|e| format!("Could not store update data: {e}"))?;
    }
    if length.is_some_and(|size| count != size) {
        return Err("Update response ended before the advertised size.".into());
    }
    Ok(count)
}

pub fn latest() -> Result<Option<Vec<u8>>, String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let response = winhttp::Response::get(API_HOST, LATEST, "application/vnd.github+json")?;
    match response.status()? {
        404 => Ok(None), // GitHub returns 404 when the public repository has no stable release.
        200 => {
            let length = response.length()?;
            let mut bytes = Vec::new();
            copy_body(response, &mut bytes, FEED_LIMIT, length, deadline)?;
            Ok(Some(bytes))
        }
        code => Err(format!("GitHub release check returned HTTP {code}.")),
    }
}

pub fn download(url: &str, target: &mut File, max: u64) -> Result<u64, String> {
    get_asset(original_path(url)?, target, max.min(ASSET_LIMIT))
}

fn get_asset(origin_path: &str, output: &mut impl Write, max: u64) -> Result<u64, String> {
    let deadline = Instant::now() + Duration::from_secs(10 * 60);
    let mut response =
        winhttp::Response::get("github.com", origin_path, "application/octet-stream")?;
    for hop in 0..=3 {
        match response.status()? {
            200 => {
                let length = response.length()?;
                return copy_body(response, output, max, length, deadline);
            }
            301 | 302 | 303 | 307 | 308 if hop < 3 => {
                let location = response.location()?;
                let path = cdn_path(&location)?;
                response = winhttp::Response::get(
                    "release-assets.githubusercontent.com",
                    path,
                    "application/octet-stream",
                )?;
            }
            code => return Err(format!("GitHub asset download returned HTTP {code}.")),
        }
    }
    Err("Too many GitHub release asset redirects.".into())
}
