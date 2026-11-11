mod common;

use std::fs;

use backlog::net::UreqClient;
use backlog::selfcmd::{
    self, InstallOutcome, ReleaseSource, SelfError, Target, UpdateOutcome, UpdateRequest,
    sha256_hex,
};
use backlog::version::Version;
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::json;
use tempfile::TempDir;

use common::{Route, Server, serve};

const NEW_TAG: &str = "v9.9.9";
const MUSL_BYTES: &[u8] = b"#!/bin/sh\necho musl build\n";
const GNU_BYTES: &[u8] = b"#!/bin/sh\necho gnu build\n";
const OLD_BYTES: &[u8] = b"#!/bin/sh\necho old\n";

struct Fake {
    source: ReleaseSource,
    _server: Server,
}

fn fake_release(build_routes: impl FnOnce(&str) -> Vec<Route>) -> Fake {
    let server = serve(build_routes);
    Fake {
        source: ReleaseSource {
            api_base: server.base.clone(),
            repo: "owner/repo".to_owned(),
        },
        _server: server,
    }
}

fn release_routes(base: &str, tag: &str, musl_sum: String, with_sums: bool) -> Vec<Route> {
    let mut assets = vec![
        json!({"name": "backlog-x86_64-unknown-linux-musl", "browser_download_url": format!("{base}/dl/musl")}),
        json!({"name": "backlog-x86_64-unknown-linux-gnu", "browser_download_url": format!("{base}/dl/gnu")}),
    ];
    if with_sums {
        assets
            .push(json!({"name": "SHA256SUMS", "browser_download_url": format!("{base}/dl/sums")}));
    }
    let release = json!({"tag_name": tag, "assets": assets}).to_string();
    let sums = format!(
        "{musl_sum}  backlog-x86_64-unknown-linux-musl\n{}  backlog-x86_64-unknown-linux-gnu\n",
        sha256_hex(GNU_BYTES)
    );
    vec![
        Route::ok("/repos/owner/repo/releases/latest", release.clone()),
        Route::ok(format!("/repos/owner/repo/releases/tags/{tag}"), release),
        Route::ok("/dl/musl", MUSL_BYTES),
        Route::ok("/dl/gnu", GNU_BYTES),
        Route::ok("/dl/sums", sums),
    ]
}

fn temp_exe() -> (TempDir, Utf8PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let exe = Utf8PathBuf::from_path_buf(tmp.path().join("backlog")).expect("utf8");
    fs::write(&exe, OLD_BYTES).expect("write");
    (tmp, exe)
}

fn client() -> UreqClient {
    UreqClient::new("backlog-test".to_owned())
}

fn request(check_only: bool) -> UpdateRequest {
    UpdateRequest {
        version: None,
        check_only,
    }
}

fn leftovers(exe: &Utf8Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(exe.parent().expect("parent"))
        .expect("readdir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn update_installs_the_asset_for_the_running_target_after_verifying_its_checksum() {
    let fake = fake_release(|base| release_routes(base, NEW_TAG, sha256_hex(MUSL_BYTES), true));
    let (_tmp, exe) = temp_exe();
    let outcome = selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxMusl,
        &exe,
        &request(false),
    )
    .expect("update");
    assert_eq!(
        outcome,
        UpdateOutcome::Updated {
            from: Version::current(),
            to: Version {
                major: 9,
                minor: 9,
                patch: 9
            }
        }
    );
    assert_eq!(fs::read(&exe).expect("read"), MUSL_BYTES);
    let expected: &[&str] = if cfg!(windows) {
        &["backlog", "backlog.old"]
    } else {
        &["backlog"]
    };
    assert_eq!(leftovers(&exe), expected);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&exe).expect("meta").permissions().mode() & 0o777,
            0o755
        );
    }

    let (_tmp, exe) = temp_exe();
    selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxGnu,
        &exe,
        &request(false),
    )
    .expect("update");
    assert_eq!(fs::read(&exe).expect("read"), GNU_BYTES);
}

#[test]
fn a_checksum_mismatch_refuses_and_leaves_the_executable_alone() {
    let fake =
        fake_release(|base| release_routes(base, NEW_TAG, sha256_hex(b"something else"), true));
    let (_tmp, exe) = temp_exe();
    let error = selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxMusl,
        &exe,
        &request(false),
    )
    .expect_err("mismatch");
    assert!(matches!(
        error,
        SelfError::ChecksumMismatch { expected, actual, .. }
            if expected == sha256_hex(b"something else") && actual == sha256_hex(MUSL_BYTES)
    ));
    assert_eq!(fs::read(&exe).expect("read"), OLD_BYTES);
    assert_eq!(leftovers(&exe), vec!["backlog".to_owned()]);
}

#[test]
fn a_release_without_checksums_is_refused() {
    let fake = fake_release(|base| release_routes(base, NEW_TAG, sha256_hex(MUSL_BYTES), false));
    let (_tmp, exe) = temp_exe();
    let error = selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxMusl,
        &exe,
        &request(false),
    )
    .expect_err("no sums");
    assert!(matches!(error, SelfError::MissingAsset { name, .. } if name == "SHA256SUMS"));
    assert_eq!(fs::read(&exe).expect("read"), OLD_BYTES);
}

#[test]
fn a_release_without_an_asset_for_the_target_is_refused() {
    let fake = fake_release(|base| release_routes(base, NEW_TAG, sha256_hex(MUSL_BYTES), true));
    let (_tmp, exe) = temp_exe();
    let error = selfcmd::update(
        &client(),
        &fake.source,
        Target::Aarch64Apple,
        &exe,
        &request(false),
    )
    .expect_err("no asset");
    assert!(
        matches!(error, SelfError::MissingAsset { name, .. } if name == "backlog-aarch64-apple-darwin")
    );
}

#[test]
fn check_only_reports_without_downloading_and_an_old_release_is_up_to_date() {
    let fake = fake_release(|base| release_routes(base, NEW_TAG, sha256_hex(MUSL_BYTES), true));
    let (_tmp, exe) = temp_exe();
    let outcome = selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxMusl,
        &exe,
        &request(true),
    )
    .expect("check");
    assert_eq!(
        outcome,
        UpdateOutcome::Available {
            current: Version::current(),
            latest: Version {
                major: 9,
                minor: 9,
                patch: 9
            }
        }
    );
    assert_eq!(fs::read(&exe).expect("read"), OLD_BYTES);

    let stale = fake_release(|base| release_routes(base, "v0.0.1", sha256_hex(MUSL_BYTES), true));
    let outcome = selfcmd::update(
        &client(),
        &stale.source,
        Target::X86_64LinuxMusl,
        &exe,
        &request(false),
    )
    .expect("stale");
    assert_eq!(
        outcome,
        UpdateOutcome::UpToDate {
            current: Version::current()
        }
    );
}

#[test]
fn an_explicit_version_fetches_that_tag() {
    let fake = fake_release(|base| release_routes(base, NEW_TAG, sha256_hex(MUSL_BYTES), true));
    let (_tmp, exe) = temp_exe();
    let wanted = UpdateRequest {
        version: Version::parse("9.9.9"),
        check_only: false,
    };
    selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxMusl,
        &exe,
        &wanted,
    )
    .expect("update");
    assert_eq!(fs::read(&exe).expect("read"), MUSL_BYTES);

    let missing = UpdateRequest {
        version: Version::parse("1.2.3"),
        check_only: false,
    };
    let error = selfcmd::update(
        &client(),
        &fake.source,
        Target::X86_64LinuxMusl,
        &exe,
        &missing,
    )
    .expect_err("no such tag");
    assert!(matches!(error, SelfError::NoRelease { .. }));
}

#[test]
fn install_copies_the_binary_and_refuses_to_replace_a_different_one_without_force() {
    let (tmp, exe) = temp_exe();
    let dir = Utf8PathBuf::from_path_buf(tmp.path().join("nested/bin")).expect("utf8");
    let dest = dir.join(format!("backlog{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(
        selfcmd::install(&exe, &dir, false).expect("install"),
        InstallOutcome::Installed { dest: dest.clone() }
    );
    assert_eq!(fs::read(&dest).expect("read"), OLD_BYTES);
    assert_eq!(
        selfcmd::install(&exe, &dir, false).expect("again"),
        InstallOutcome::AlreadyInstalled { dest: dest.clone() }
    );

    fs::write(&dest, b"different").expect("write");
    assert!(matches!(
        selfcmd::install(&exe, &dir, false),
        Err(SelfError::Exists { .. })
    ));
    assert_eq!(fs::read(&dest).expect("read"), b"different");
    assert_eq!(
        selfcmd::install(&exe, &dir, true).expect("force"),
        InstallOutcome::Installed { dest: dest.clone() }
    );
    assert_eq!(fs::read(&dest).expect("read"), OLD_BYTES);
}
