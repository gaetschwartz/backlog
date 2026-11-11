use camino::{Utf8Component, Utf8Path, Utf8PathBuf};

pub const ENV_PATH: &str = "BACKLOG_PATH";
pub const CONFIG_FILE: &str = ".config.toml";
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

pub fn locate_backlog_dir(cwd: &Utf8Path) -> Utf8PathBuf {
    if let Some(configured) = configured_dir_from_env() {
        return backlog_dir(cwd, Some(&configured));
    }
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join(DEFAULT_DIR_NAME);
        if candidate.join(CONFIG_FILE).is_file() {
            return candidate;
        }
    }
    cwd.join(DEFAULT_DIR_NAME)
}
