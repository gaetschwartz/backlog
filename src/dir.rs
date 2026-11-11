use std::io;

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use serde::Deserialize;

use crate::error::Hint;

pub const ENV_PATH: &str = "BACKLOG_PATH";
pub const CONFIG_FILE: &str = ".config.toml";
pub const POINTER_FILE: &str = ".backlog.toml";
pub const ENTRY_EXTENSION: &str = "toml";
pub const DEFAULT_DIR_NAME: &str = "backlog";

pub fn canonicalize(path: &Utf8Path) -> std::io::Result<Utf8PathBuf> {
    let resolved = dunce::canonicalize(path.as_std_path())?;
    Utf8PathBuf::from_path_buf(resolved).map_err(|resolved| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("path is not valid UTF-8: {}", resolved.display()),
        )
    })
}

pub fn lexical_normalize(path: &Utf8Path) -> Utf8PathBuf {
    let mut out = Utf8PathBuf::new();
    for component in path.components() {
        match component {
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_str()),
        }
    }
    out
}

pub fn configured_dir_from_env() -> Option<String> {
    std::env::var(ENV_PATH)
        .ok()
        .filter(|value| !value.is_empty())
}

pub fn backlog_dir(base: &Utf8Path, configured: Option<&str>) -> Utf8PathBuf {
    match configured.filter(|value| !value.is_empty()) {
        None => base.join(DEFAULT_DIR_NAME),
        Some(value) if Utf8Path::new(value).is_absolute() => {
            lexical_normalize(Utf8Path::new(value))
        }
        Some(value) => lexical_normalize(&base.join(value)),
    }
}

#[oopsie::oopsie]
pub enum PointerError {
    #[oopsie("cannot read the pointer file")]
    Unreadable {
        path: Utf8PathBuf,
        source: io::Error,
    },
    #[oopsie("cannot parse the pointer file")]
    Unparsable {
        path: Utf8PathBuf,
        source: toml::de::Error,
    },
    #[oopsie("dir {dir:?} is absolute; it must be relative to the repository top level")]
    Absolute { path: Utf8PathBuf, dir: String },
    #[oopsie("dir {dir:?} leaves the repository")]
    Escapes { path: Utf8PathBuf, dir: String },
    #[oopsie("dir {dir:?} has no {CONFIG_FILE}")]
    MissingConfig { path: Utf8PathBuf, dir: String },
}

impl PointerError {
    pub fn path(&self) -> &Utf8Path {
        match self {
            Self::Unreadable { path, .. }
            | Self::Unparsable { path, .. }
            | Self::Absolute { path, .. }
            | Self::Escapes { path, .. }
            | Self::MissingConfig { path, .. } => path,
        }
    }
}

impl Hint for PointerError {
    fn hints(&self) -> Vec<String> {
        vec![format!(
            "{POINTER_FILE} holds `dir = \"<path>\"`, relative to its own directory, naming a directory that has {CONFIG_FILE}; fix or delete it"
        )]
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pointer {
    dir: String,
}

fn read_pointer(file: &Utf8Path, base: &Utf8Path) -> Result<Utf8PathBuf, PointerError> {
    let text = std::fs::read_to_string(file).map_err(|source| PointerError::Unreadable {
        path: file.to_owned(),
        source,
    })?;
    let pointer: Pointer = toml::from_str(&text).map_err(|source| PointerError::Unparsable {
        path: file.to_owned(),
        source,
    })?;
    let relative = Utf8Path::new(&pointer.dir);
    let rooted = relative
        .components()
        .any(|part| matches!(part, Utf8Component::Prefix(_) | Utf8Component::RootDir));
    if rooted {
        return Err(PointerError::Absolute {
            path: file.to_owned(),
            dir: pointer.dir,
        });
    }
    let target = lexical_normalize(&base.join(relative));
    let inside = target
        .strip_prefix(base)
        .is_ok_and(|rest| !rest.as_str().is_empty());
    if !inside {
        return Err(PointerError::Escapes {
            path: file.to_owned(),
            dir: pointer.dir,
        });
    }
    if !target.join(CONFIG_FILE).is_file() {
        return Err(PointerError::MissingConfig {
            path: file.to_owned(),
            dir: pointer.dir,
        });
    }
    Ok(target)
}

pub fn is_repository_root(dir: &Utf8Path) -> bool {
    dir.join(".git").symlink_metadata().is_ok()
}

/// Walks up from `start` to the repository root (the first directory holding `.git`); at each directory a `.backlog.toml` pointer wins over `backlog/.config.toml`.
pub fn find_upward(start: &Utf8Path) -> Result<Option<Utf8PathBuf>, PointerError> {
    for ancestor in start.ancestors() {
        let pointer = ancestor.join(POINTER_FILE);
        if pointer.is_file() {
            return read_pointer(&pointer, ancestor).map(Some);
        }
        let candidate = ancestor.join(DEFAULT_DIR_NAME);
        if candidate.join(CONFIG_FILE).is_file() {
            return Ok(Some(candidate));
        }
        if is_repository_root(ancestor) {
            break;
        }
    }
    Ok(None)
}

/// `configured` (the `BACKLOG_PATH` value) wins; otherwise [`find_upward`].
pub fn locate_with(
    start: &Utf8Path,
    configured: Option<&str>,
) -> Result<Option<Utf8PathBuf>, PointerError> {
    match configured.filter(|value| !value.is_empty()) {
        Some(value) => Ok(Some(backlog_dir(start, Some(value)))),
        None => find_upward(start),
    }
}

/// Filesystem-only discovery for callers that fail open; a broken pointer file counts as no backlog.
pub fn discover_backlog_dir(start: &Utf8Path, configured: Option<&str>) -> Option<Utf8PathBuf> {
    locate_with(start, configured).ok().flatten()
}
