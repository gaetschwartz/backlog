mod common;

#[cfg(unix)]
use std::fs;
use std::process::{Command, Output};

use backlog::selfcmd::{Target, sha256_hex};
use camino::{Utf8Path, Utf8PathBuf};
use common::{Route, serve};

const BINARY: &[u8] = b"#!/bin/sh\necho backlog 9.9.9\n";
const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh");

fn run_script(base: &str, dir: &Utf8Path, extra: &[&str], version_env: Option<&str>) -> Output {
    let mut command = Command::new("sh");
    command
        .arg(SCRIPT)
        .arg("--dir")
        .arg(dir)
        .args(extra)
        .env("BACKLOG_BASE_URL", base)
        .env("NO_COLOR", "1");
    if let Some(version) = version_env {
        command.env("BACKLOG_VERSION", version);
    }
    command.output().expect("sh runs")
}

fn routes(prefix: &str, asset: &str, sum_of: &[u8]) -> Vec<Route> {
    vec![
        Route::ok(format!("{prefix}/{asset}"), BINARY),
        Route::ok(
            format!("{prefix}/SHA256SUMS"),
            format!(
                "{}  {asset}\n{}  other-file\n",
                sha256_hex(sum_of),
                sha256_hex(b"x")
            ),
        ),
    ]
}

fn target_dir() -> (tempfile::TempDir, Utf8PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = Utf8PathBuf::from_path_buf(tmp.path().join("bin")).expect("utf8");
    (tmp, dir)
}

#[cfg(unix)]
#[test]
fn the_script_downloads_the_asset_the_binary_itself_would_pick_and_installs_it() {
    let Some(target) = Target::compiled() else {
        return;
    };
    let asset = target.asset_name();
    let server = serve(|_| routes("/releases/latest/download", &asset, BINARY));
    let (_tmp, dir) = target_dir();
    let output = run_script(&server.base, &dir, &[], None);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.join("backlog")).expect("installed"), BINARY);
    let installed = Command::new(dir.join("backlog")).output().expect("runs");
    assert_eq!(
        String::from_utf8_lossy(&installed.stdout),
        "backlog 9.9.9\n"
    );
}

#[cfg(unix)]
#[test]
fn the_script_installs_a_pinned_version_from_its_tag() {
    let Some(target) = Target::compiled() else {
        return;
    };
    let asset = target.asset_name();
    let server = serve(|_| routes("/releases/download/v1.2.3", &asset, BINARY));
    let (_tmp, dir) = target_dir();
    let output = run_script(&server.base, &dir, &[], Some("v1.2.3"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.join("backlog")).expect("installed"), BINARY);
}

#[test]
fn a_checksum_mismatch_installs_nothing() {
    let Some(target) = Target::compiled() else {
        return;
    };
    let asset = target.asset_name();
    let server = serve(|_| routes("/releases/latest/download", &asset, b"tampered"));
    let (_tmp, dir) = target_dir();
    let output = run_script(&server.base, &dir, &[], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(!dir.exists());
}

#[test]
fn an_unknown_release_fails_before_touching_the_directory() {
    let server = serve(|_| Vec::new());
    let (_tmp, dir) = target_dir();
    let output = run_script(&server.base, &dir, &["--version", "0.0.0"], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(!dir.exists());
}
