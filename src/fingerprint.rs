use std::fs::{self, Metadata};
use std::io::ErrorKind;

use camino::{Utf8Path, Utf8PathBuf};
use oopsie::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::dir::ENTRY_EXTENSION;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Fingerprint(String);

impl Fingerprint {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[oopsie::oopsie]
pub enum FingerprintError {
    #[oopsie("cannot list {dir}")]
    ListDir {
        dir: Utf8PathBuf,
        source: std::io::Error,
    },
    #[oopsie("cannot stat {path}")]
    Stat {
        path: Utf8PathBuf,
        source: std::io::Error,
    },
}

#[derive(Clone, Copy)]
enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

impl EntryKind {
    fn of(metadata: &Metadata) -> Self {
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            Self::Symlink
        } else if file_type.is_dir() {
            Self::Directory
        } else if file_type.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }

    fn tag(self) -> u8 {
        match self {
            Self::File => 1,
            Self::Directory => 2,
            Self::Symlink => 3,
            Self::Other => 4,
        }
    }
}

struct EntryStat {
    name: String,
    kind: EntryKind,
    size: u64,
    stamps: [i64; STAMP_COUNT],
}

const STAMP_COUNT: usize = 4;

#[cfg(unix)]
fn stamps(metadata: &Metadata) -> [i64; STAMP_COUNT] {
    use std::os::unix::fs::MetadataExt;
    [
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    ]
}

#[cfg(not(unix))]
fn stamps(metadata: &Metadata) -> [i64; STAMP_COUNT] {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    [
        i64::try_from(modified.as_secs()).unwrap_or(i64::MAX),
        i64::from(modified.subsec_nanos()),
        0,
        0,
    ]
}

fn hex(bytes: &[u8]) -> String {
    const NIBBLE_BITS: u32 = 4;
    const HEX_RADIX: u32 = 16;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        for nibble in [u32::from(*byte) >> NIBBLE_BITS, u32::from(*byte) & 0xf] {
            out.extend(char::from_digit(nibble, HEX_RADIX));
        }
    }
    out
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(unix)]
fn fold_content(
    _hasher: &mut Sha256,
    _path: &Utf8Path,
    _kind: EntryKind,
) -> Result<(), FingerprintError> {
    Ok(())
}

#[cfg(not(unix))]
fn fold_content(
    hasher: &mut Sha256,
    path: &Utf8Path,
    kind: EntryKind,
) -> Result<(), FingerprintError> {
    if !matches!(kind, EntryKind::File) {
        return Ok(());
    }
    match fs::read(path) {
        Ok(bytes) => hasher.update(&bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(source) => {
            return Err(fingerprint_oopsies::Stat {
                path: path.to_owned(),
            }
            .build_error(source));
        }
    }
    Ok(())
}

pub fn backlog_fingerprint(dir: &Utf8Path) -> Result<Fingerprint, FingerprintError> {
    let suffix = format!(".{ENTRY_EXTENSION}");
    let mut stats: Vec<EntryStat> = Vec::new();
    for entry in fs::read_dir(dir).context(fingerprint_oopsies::ListDir { dir })? {
        let entry = entry.context(fingerprint_oopsies::ListDir { dir })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(&suffix) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(fingerprint_oopsies::Stat {
                    path: dir.join(&name),
                }
                .build_error(source));
            }
        };
        stats.push(EntryStat {
            kind: EntryKind::of(&metadata),
            size: metadata.len(),
            stamps: stamps(&metadata),
            name,
        });
    }
    stats.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    let mut hasher = Sha256::new();
    for stat in &stats {
        fold_content(&mut hasher, &dir.join(&stat.name), stat.kind)?;
        hasher.update(stat.name.as_bytes());
        hasher.update([0, stat.kind.tag()]);
        hasher.update(stat.size.to_le_bytes());
        for stamp in stat.stamps {
            hasher.update(stamp.to_le_bytes());
        }
    }
    Ok(Fingerprint(hex(&hasher.finalize())))
}
