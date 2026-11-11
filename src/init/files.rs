use std::fs;
use std::io::{self, Write};

use camino::{Utf8Path, Utf8PathBuf};

use super::error::InitError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMode {
    Regular,
    Executable,
}

pub fn io_error(path: &Utf8Path) -> impl FnOnce(io::Error) -> InitError {
    let path = path.to_owned();
    move |source| InitError::Io { path, source }
}

pub fn is_symlink(path: &Utf8Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

pub fn read_optional(path: &Utf8Path) -> Result<Option<String>, InitError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(InitError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

pub fn read_optional_lossy(path: &Utf8Path) -> Result<Option<String>, InitError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(InitError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(unix)]
pub fn has_mode(path: &Utf8Path, mode: FileMode) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o777 == unix_mode(mode))
}

#[cfg(not(unix))]
pub fn has_mode(_path: &Utf8Path, _mode: FileMode) -> bool {
    true
}

#[cfg(unix)]
const fn unix_mode(mode: FileMode) -> u32 {
    match mode {
        FileMode::Regular => 0o644,
        FileMode::Executable => 0o755,
    }
}

#[cfg(unix)]
fn set_mode(file: &fs::File, mode: FileMode) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(unix_mode(mode)))
}

#[cfg(not(unix))]
fn set_mode(_file: &fs::File, _mode: FileMode) -> io::Result<()> {
    Ok(())
}

pub fn staging_path(path: &Utf8Path) -> Utf8PathBuf {
    let name = path.file_name().unwrap_or("file");
    path.with_file_name(format!(".{name}.tmp-{}", std::process::id()))
}

pub fn write_atomic(path: &Utf8Path, bytes: &[u8], mode: FileMode) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let target = if is_symlink(path) {
        crate::dir::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let staged = staging_path(&target);
    let result = write_and_rename(&staged, &target, bytes, mode);
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

fn write_and_rename(
    staged: &Utf8Path,
    target: &Utf8Path,
    bytes: &[u8],
    mode: FileMode,
) -> io::Result<()> {
    let mut file = fs::File::create(staged)?;
    file.write_all(bytes)?;
    set_mode(&file, mode)?;
    file.sync_all()?;
    drop(file);
    fs::rename(staged, target)
}
