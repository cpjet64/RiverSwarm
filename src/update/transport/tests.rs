use super::*;
use std::io::Cursor;

#[test]
fn downloads_only_exact_assets_for_the_version_in_the_tag() {
    let version = "1.21.0-rc.1%2B13";
    for suffix in ["-setup.exe", ".zip", "-setup.exe.cat", ".zip.cat"] {
        let url = format!("{ORIGIN}v{version}/RiverSwarm-{version}-windows-x64{suffix}");
        assert_eq!(
            original_path(&url).unwrap(),
            url.strip_prefix("https://github.com").unwrap()
        );
    }
    let valid = format!("{ORIGIN}v1.1.0/RiverSwarm-1.1.0-windows-x64.zip");
    for url in [
        valid.replace("github.com/", "github.com.example/"),
        valid.replace("github.com", "user@github.com"),
        valid.replace("github.com", "github.com:443"),
        valid.replace("https://", "http://"),
        valid.replace("cpjet64", "different"),
        valid.replace("v1.1.0/", "v2.0.0/"),
        valid.replace("v1.1.0/", "v1.1.0/../"),
        valid.replace("1.1.0-windows", "1.1.0%2Fextra-windows"),
        format!("{valid}?sig=x"),
        format!("{valid}#fragment"),
        format!("{valid}.ps1"),
        valid.replace(".zip", ".exe"),
        valid.replace(".zip", ".msi"),
        valid.replace(".zip", "-setup.exe.zip"),
    ] {
        assert!(original_path(&url).is_err(), "unexpected asset accepted");
    }
}

#[test]
fn redirects_are_confined_to_the_repository_on_the_release_assets_cdn() {
    let good = format!("{CDN}{ASSET_PATH}26b8a21d-c49f-49b3-b30a-de67f167b800?x=a%2Bb");
    let path = cdn_path(&good).unwrap();
    assert!(path.starts_with(ASSET_PATH));
    assert!(path.ends_with("?x=a%2Bb"));
    for url in [
        good.replace(CDN, "http://release-assets.githubusercontent.com"),
        good.replace(CDN, &format!("{CDN}.untrusted.example")),
        good.replace(CDN, &format!("{CDN}@example.com")),
        good.replace(CDN, &format!("{CDN}:443")),
        good.replace("1520376914/", "1/"),
        good.replace(ASSET_PATH, "/"),
        good.replace(ASSET_PATH, &format!("{ASSET_PATH}%2E%2E/")),
        good.replace("26b8", "../26b8"),
        good.replace("26b8", "\\26b8"),
        format!("{good}#fragment"),
        format!("{good}\r\n"),
    ] {
        assert!(cdn_path(&url).is_err(), "unexpected redirect accepted");
    }
}

#[test]
fn response_size_limits_apply_to_advertised_and_chunked_bodies() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut out = Vec::new();
    assert_eq!(
        copy_body(Cursor::new(b"123"), &mut out, 3, Some(3), deadline).unwrap(),
        3
    );
    assert_eq!(out, b"123");
    for (limit, advertised) in [(2, Some(3)), (2, None), (5, Some(2)), (5, Some(4))] {
        assert!(
            copy_body(
                Cursor::new(b"123"),
                &mut Vec::new(),
                limit,
                advertised,
                deadline
            )
            .is_err()
        );
    }
    assert!(copy_body(Cursor::new(b"a"), &mut Vec::new(), 2, None, Instant::now()).is_err());
}

#[test]
#[ignore = "requires public GitHub HTTPS; explicitly run for Windows release qualification"]
fn reads_live_anonymous_release_metadata_and_validates_the_github_asset_redirect() {
    if let Some(feed) = latest().unwrap() {
        assert!(feed.starts_with(b"{"));
    }
    let mut bytes = Vec::new();
    let path = "/cpjet64/RiverSwarm/releases/download/v0.0.0-mirrorcheck.1/mirror-proof.txt";
    assert_eq!(get_asset(path, &mut bytes, 107).unwrap(), 107);
    assert_eq!(
        bytes,
        b"RiverSwarm GitLab-to-GitHub verification\nRun c15208ab-3480-4973-bc5b-49c95c83bc7f\nTag v0.0.0-mirrorcheck.1\n"
    );
}
