pub mod hint;
pub mod target;

use std::io;

use camino::{Utf8Path, Utf8PathBuf};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use self::hint::{Shell, default_install_dir, dir_on_path};
pub use self::target::Target;
use crate::error::{Error, Hint};
use crate::init::files::{self, FileMode};
use crate::init::style::{Mark, Style};
use crate::net::{Accept, Http, NetError, UreqClient};
use crate::version::{self, Version};

pub const RELEASE_REPO: &str = "gaetschwartz/backlog";
pub const ENV_RELEASE_REPO: &str = "BACKLOG_RELEASE_REPO";
pub const ENV_API_BASE: &str = "BACKLOG_API_BASE";
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const CHECKSUMS_ASSET: &str = "SHA256SUMS";
pub const JSON_LIMIT_BYTES: u64 = 4 * 1024 * 1024;
pub const CHECKSUMS_LIMIT_BYTES: u64 = 1024 * 1024;
pub const BINARY_LIMIT_BYTES: u64 = 256 * 1024 * 1024;

const BINARY_NAME: &str = "backlog";
const SHELL_VAR: &str = "SHELL";
const HOME_VAR: &str = "HOME";
const PATH_VAR: &str = "PATH";
const REPLACED_SUFFIX: &str = "old";

#[derive(clap::Args, Clone, Debug)]
pub struct SelfArgs {
    #[command(subcommand)]
    pub command: SelfCommand,
}

#[derive(clap::Subcommand, Clone, Debug)]
pub enum SelfCommand {
    Install {
        #[arg(long, value_name = "DIR")]
        dir: Option<Utf8PathBuf>,
        #[arg(long)]
        force: bool,
    },
    Update {
        #[arg(long = "check")]
        check_only: bool,
        #[arg(long, value_name = "VERSION")]
        version: Option<String>,
    },
}

#[oopsie::oopsie]
pub enum SelfError {
    #[oopsie("no release binary exists for {triple}")]
    UnsupportedPlatform { triple: String },
    #[oopsie("cannot locate the running executable")]
    CurrentExe { source: io::Error },
    #[oopsie("cannot determine the default install directory")]
    NoDefaultDir,
    #[oopsie("not a version: {text}")]
    BadVersion { text: String },
    #[oopsie("the release tag {tag} is not a version")]
    BadTag { tag: String },
    #[oopsie("no release found")]
    NoRelease { source: NetError },
    #[oopsie("download failed")]
    Download { source: NetError },
    #[oopsie("cannot parse the release description")]
    ReleaseParse { source: serde_json::Error },
    #[oopsie("release {tag} has no asset {name}")]
    MissingAsset { tag: String, name: String },
    #[oopsie("{asset} has no entry in {checksums}")]
    MissingChecksum { asset: String, checksums: String },
    #[oopsie("checksum mismatch for {asset}")]
    ChecksumMismatch {
        asset: String,
        expected: String,
        actual: String,
    },
    #[oopsie("{dir} is not writable")]
    NotWritable { dir: Utf8PathBuf, source: io::Error },
    #[oopsie("{dest} already exists and differs")]
    Exists { dest: Utf8PathBuf },
    #[oopsie("{path}: input/output error")]
    Io {
        path: Utf8PathBuf,
        source: io::Error,
    },
    #[oopsie("the background task failed")]
    Join { source: tokio::task::JoinError },
}

impl Hint for SelfError {
    fn hints(&self) -> Vec<String> {
        match self {
            Self::NotWritable { .. } => {
                vec![
                    "install to a directory you own with `backlog self install --dir <DIR>`"
                        .to_owned(),
                ]
            }
            Self::Exists { .. } => {
                vec!["pass --force to replace it, or run `backlog self update` there".to_owned()]
            }
            Self::ChecksumMismatch {
                expected, actual, ..
            } => {
                vec![format!(
                    "expected {expected}, got {actual}; nothing was replaced"
                )]
            }
            Self::UnsupportedPlatform { .. } => vec![
                "build from source: cargo install --git https://github.com/gaetschwartz/backlog"
                    .to_owned(),
            ],
            Self::NoDefaultDir => vec!["pass --dir".to_owned()],
            Self::BadVersion { .. }
            | Self::BadTag { .. }
            | Self::CurrentExe { .. }
            | Self::NoRelease { .. }
            | Self::Download { .. }
            | Self::ReleaseParse { .. }
            | Self::MissingAsset { .. }
            | Self::MissingChecksum { .. }
            | Self::Io { .. }
            | Self::Join { .. } => Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseSource {
    pub api_base: String,
    pub repo: String,
}

impl ReleaseSource {
    pub fn from_env() -> Self {
        let read = |name: &str, default: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        Self {
            api_base: read(ENV_API_BASE, DEFAULT_API_BASE),
            repo: read(ENV_RELEASE_REPO, RELEASE_REPO),
        }
    }

    fn release_url(&self, version: Option<Version>) -> String {
        let base = self.api_base.trim_end_matches('/');
        match version {
            None => format!("{base}/repos/{}/releases/latest", self.repo),
            Some(version) => format!("{base}/repos/{}/releases/tags/v{version}", self.repo),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateRequest {
    pub version: Option<Version>,
    pub check_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate { current: Version },
    Available { current: Version, latest: Version },
    Updated { from: Version, to: Version },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed { dest: Utf8PathBuf },
    AlreadyInstalled { dest: Utf8PathBuf },
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

impl Release {
    fn asset(&self, name: &str) -> Result<&Asset, SelfError> {
        self.assets
            .iter()
            .find(|asset| asset.name == name)
            .ok_or_else(|| SelfError::MissingAsset {
                tag: self.tag_name.clone(),
                name: name.to_owned(),
            })
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn expected_checksum<'a>(checksums: &'a str, asset: &str) -> Option<&'a str> {
    checksums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == asset).then_some(hash)
    })
}

fn fetch_release(
    http: &dyn Http,
    source: &ReleaseSource,
    version: Option<Version>,
) -> Result<Release, SelfError> {
    let url = source.release_url(version);
    let body = http
        .get(&url, Accept::Json, JSON_LIMIT_BYTES)
        .map_err(|source| SelfError::NoRelease { source })?;
    serde_json::from_slice(&body).map_err(|source| SelfError::ReleaseParse { source })
}

fn download(http: &dyn Http, url: &str, limit_bytes: u64) -> Result<Vec<u8>, SelfError> {
    http.get(url, Accept::Binary, limit_bytes)
        .map_err(|source| SelfError::Download { source })
}

fn writable(dir: &Utf8Path) -> impl FnOnce(io::Error) -> SelfError {
    let dir = dir.to_owned();
    move |source| {
        if source.kind() == io::ErrorKind::PermissionDenied {
            SelfError::NotWritable { dir, source }
        } else {
            SelfError::Io { path: dir, source }
        }
    }
}

fn replace_executable(exe: &Utf8Path, bytes: &[u8]) -> Result<(), SelfError> {
    let dir = exe.parent().unwrap_or(Utf8Path::new("."));
    if cfg!(windows) {
        let aside = exe.with_extension(REPLACED_SUFFIX);
        let _ = std::fs::remove_file(&aside);
        std::fs::rename(exe, &aside).map_err(writable(dir))?;
        if let Err(source) = files::write_atomic(exe, bytes, FileMode::Executable) {
            let _ = std::fs::rename(&aside, exe);
            return Err(writable(dir)(source));
        }
        return Ok(());
    }
    files::write_atomic(exe, bytes, FileMode::Executable).map_err(writable(dir))
}

pub fn update(
    http: &dyn Http,
    source: &ReleaseSource,
    target: Target,
    exe: &Utf8Path,
    request: &UpdateRequest,
) -> Result<UpdateOutcome, SelfError> {
    let release = fetch_release(http, source, request.version)?;
    let latest = Version::parse(&release.tag_name).ok_or_else(|| SelfError::BadTag {
        tag: release.tag_name.clone(),
    })?;
    let current = Version::current();
    let up_to_date = match request.version {
        None => latest <= current,
        Some(_) => latest == current,
    };
    if up_to_date {
        return Ok(UpdateOutcome::UpToDate { current });
    }
    if request.check_only {
        return Ok(UpdateOutcome::Available { current, latest });
    }
    let asset_name = target.asset_name();
    let asset = release.asset(&asset_name)?;
    let checksums_asset = release.asset(CHECKSUMS_ASSET)?;
    let checksums = download(
        http,
        &checksums_asset.browser_download_url,
        CHECKSUMS_LIMIT_BYTES,
    )?;
    let checksums = String::from_utf8_lossy(&checksums);
    let expected =
        expected_checksum(&checksums, &asset_name).ok_or_else(|| SelfError::MissingChecksum {
            asset: asset_name.clone(),
            checksums: CHECKSUMS_ASSET.to_owned(),
        })?;
    let binary = download(http, &asset.browser_download_url, BINARY_LIMIT_BYTES)?;
    let actual = sha256_hex(&binary);
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(SelfError::ChecksumMismatch {
            asset: asset_name,
            expected: expected.to_owned(),
            actual,
        });
    }
    replace_executable(exe, &binary)?;
    Ok(UpdateOutcome::Updated {
        from: current,
        to: latest,
    })
}

pub fn install(exe: &Utf8Path, dir: &Utf8Path, force: bool) -> Result<InstallOutcome, SelfError> {
    let dest = dir.join(format!("{BINARY_NAME}{}", std::env::consts::EXE_SUFFIX));
    let bytes = std::fs::read(exe).map_err(|source| SelfError::Io {
        path: exe.to_owned(),
        source,
    })?;
    match std::fs::read(&dest) {
        Ok(existing) if existing == bytes => return Ok(InstallOutcome::AlreadyInstalled { dest }),
        Ok(_) if !force => return Err(SelfError::Exists { dest }),
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(SelfError::Io { path: dest, source }),
    }
    files::write_atomic(&dest, &bytes, FileMode::Executable).map_err(writable(dir))?;
    Ok(InstallOutcome::Installed { dest })
}

fn current_exe() -> Result<Utf8PathBuf, SelfError> {
    let path = std::env::current_exe().map_err(|source| SelfError::CurrentExe { source })?;
    Utf8PathBuf::from_path_buf(path).map_err(|path| SelfError::Io {
        path: Utf8PathBuf::from(path.to_string_lossy().into_owned()),
        source: io::Error::new(io::ErrorKind::InvalidData, "the path is not valid UTF-8"),
    })
}

fn absolute(path: &Utf8Path) -> Result<Utf8PathBuf, SelfError> {
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let cwd = std::env::current_dir().map_err(|source| SelfError::Io {
        path: path.to_owned(),
        source,
    })?;
    let cwd = Utf8PathBuf::from_path_buf(cwd).map_err(|_| SelfError::Io {
        path: path.to_owned(),
        source: io::Error::from(io::ErrorKind::InvalidData),
    })?;
    Ok(cwd.join(path))
}

fn user_agent() -> String {
    format!("{BINARY_NAME}/{}", version::CURRENT)
}

fn install_command(dir: Option<Utf8PathBuf>, force: bool, style: Style) -> Result<(), SelfError> {
    let dir = match dir {
        Some(dir) => absolute(&dir)?,
        None => default_install_dir().ok_or(SelfError::NoDefaultDir)?,
    };
    let exe = current_exe()?;
    let outcome = install(&exe, &dir, force)?;
    let version = Version::current();
    match outcome {
        InstallOutcome::Installed { dest } => {
            anstream::println!(
                "{} installed {BINARY_NAME} {version} to {}",
                style.mark(Mark::Done),
                style.bold(&dest)
            );
        }
        InstallOutcome::AlreadyInstalled { dest } => {
            anstream::println!(
                "{} {BINARY_NAME} {version} is already installed at {dest}",
                style.mark(Mark::Unchanged)
            );
        }
    }
    if !dir_on_path(&dir, std::env::var_os(PATH_VAR).as_deref()) {
        let shell = Shell::detect(std::env::var(SHELL_VAR).ok().as_deref());
        let home = std::env::var(HOME_VAR).ok().map(Utf8PathBuf::from);
        let hint = shell.path_hint(&dir, home.as_deref());
        anstream::println!(
            "{} {dir} is not on your PATH; add it with:",
            style.mark(Mark::Warn)
        );
        anstream::println!("    {}", style.bold(&hint.command));
        if let Some(file) = hint.persist_in {
            anstream::println!("  and put that line in {file} to keep it");
        }
    }
    anstream::println!("next: run `{BINARY_NAME} init` inside a git repository");
    Ok(())
}

fn update_command(
    check_only: bool,
    version: Option<String>,
    style: Style,
) -> Result<(), SelfError> {
    let version = version
        .map(|text| Version::parse(&text).ok_or(SelfError::BadVersion { text }))
        .transpose()?;
    let target = Target::compiled().ok_or_else(|| SelfError::UnsupportedPlatform {
        triple: target::COMPILED_TRIPLE.to_owned(),
    })?;
    let exe = current_exe()?;
    let http = UreqClient::new(user_agent());
    let request = UpdateRequest {
        version,
        check_only,
    };
    match update(&http, &ReleaseSource::from_env(), target, &exe, &request)? {
        UpdateOutcome::UpToDate { current } => {
            anstream::println!(
                "{} {BINARY_NAME} {current} is up to date",
                style.mark(Mark::Unchanged)
            );
        }
        UpdateOutcome::Available { current, latest } => {
            anstream::println!(
                "{} {BINARY_NAME} {latest} is available (you have {current}); run `{BINARY_NAME} self update`",
                style.mark(Mark::Warn)
            );
        }
        UpdateOutcome::Updated { from, to } => {
            anstream::println!(
                "{} updated {BINARY_NAME} {from} -> {to} at {exe}",
                style.mark(Mark::Done)
            );
        }
    }
    Ok(())
}

pub async fn run(args: SelfArgs) -> Result<(), Error> {
    let style = Style::for_stdout();
    let (label, joined) = match args.command {
        SelfCommand::Install { dir, force } => (
            "cannot install backlog",
            tokio::task::spawn_blocking(move || install_command(dir, force, style)).await,
        ),
        SelfCommand::Update {
            check_only,
            version,
        } => (
            "cannot update backlog",
            tokio::task::spawn_blocking(move || update_command(check_only, version, style)).await,
        ),
    };
    joined
        .map_err(|source| Error::wrap(label, SelfError::Join { source }))?
        .map_err(|source| Error::wrap(label, source))
}
