use camino::{Utf8Component, Utf8Path, Utf8PathBuf};

pub const ENV_PATH: &str = "BACKLOG_PATH";
pub const ENV_PATH_LEGACY: &str = "BACKLOG_NU_PATH";
pub const CONFIG_FILE: &str = ".config.nuon";
pub const ENTRY_EXTENSION: &str = "nuon";
pub const DEFAULT_DIR_NAME: &str = "backlog";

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
    [ENV_PATH, ENV_PATH_LEGACY]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

pub fn backlog_dir(base: &Utf8Path, configured: Option<&str>) -> Utf8PathBuf {
    match configured.filter(|value| !value.is_empty()) {
        None => base.join(DEFAULT_DIR_NAME),
        Some(value) if Utf8Path::new(value).is_absolute() => lexical_normalize(Utf8Path::new(value)),
        Some(value) => lexical_normalize(&base.join(value)),
    }
}
