use std::collections::HashSet;
use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use tokio::task::JoinSet;
use tracing::debug;

use crate::dir::{CONFIG_FILE, ENTRY_EXTENSION};
use crate::entry::{EntryId, is_valid_id};
use crate::error::Error;
use crate::schema::{self, Entry};

pub const ID_BYTES: usize = 3;
const TEMP_MARK: &str = "tmp";

pub fn is_entry_name(name: &str) -> bool {
    name.strip_suffix(&format!(".{ENTRY_EXTENSION}"))
        .is_some_and(is_valid_id)
}

pub fn check_id(id: &str) -> Result<(), Error> {
    if is_valid_id(id) {
        Ok(())
    } else {
        Err(Error::InvalidId {
            id: format!("{id:?}"),
        })
    }
}

pub fn entry_path(dir: &Utf8Path, id: &str) -> Result<Utf8PathBuf, Error> {
    check_id(id)?;
    Ok(dir.join(format!("{id}.{ENTRY_EXTENSION}")))
}

fn data_file_names(dir: &Utf8Path) -> Vec<String> {
    let suffix = format!(".{ENTRY_EXTENSION}");
    let Ok(read) = dir.read_dir_utf8() else {
        return Vec::new();
    };
    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_owned())
        .filter(|name| name.ends_with(&suffix) && name != CONFIG_FILE)
        .collect();
    names.sort();
    names
}

pub fn symlinked_files(dir: &Utf8Path) -> Vec<String> {
    data_file_names(dir)
        .into_iter()
        .filter(|name| {
            std::fs::symlink_metadata(dir.join(name)).is_ok_and(|m| m.file_type().is_symlink())
        })
        .collect()
}

pub fn stray_files(dir: &Utf8Path) -> Vec<String> {
    data_file_names(dir)
        .into_iter()
        .filter(|name| !is_entry_name(name))
        .collect()
}

pub fn entry_ids_on_disk(dir: &Utf8Path) -> Vec<String> {
    let suffix = format!(".{ENTRY_EXTENSION}");
    data_file_names(dir)
        .into_iter()
        .filter_map(|name| {
            name.strip_suffix(&suffix)
                .filter(|stem| is_valid_id(stem))
                .map(str::to_owned)
        })
        .collect()
}

pub fn stem_of(file: &str) -> &str {
    file.strip_suffix(&format!(".{ENTRY_EXTENSION}"))
        .unwrap_or(file)
}

pub fn parse_entry(text: &str) -> Result<Entry, String> {
    schema::parse(text).map(|parsed| parsed.entry)
}

pub fn render_entry(entry: &Entry) -> Result<String, Error> {
    toml::to_string_pretty(entry).map_err(|source| Error::EntryWrite { source })
}

pub struct FileEntry {
    pub file: String,
    pub outcome: Result<Entry, String>,
    pub schema: Option<u32>,
    pub newer_schema: bool,
}

impl FileEntry {
    pub fn from_text(file: String, text: Result<String, String>) -> Self {
        let newer_schema = text
            .as_ref()
            .ok()
            .and_then(|text| schema::peek_schema(text).ok())
            .is_some_and(|found| found > schema::LATEST);
        match text.and_then(|text| schema::parse(&text)) {
            Ok(parsed) => Self {
                file,
                outcome: Ok(parsed.entry),
                schema: Some(parsed.schema),
                newer_schema,
            },
            Err(message) => Self {
                file,
                outcome: Err(message),
                schema: None,
                newer_schema,
            },
        }
    }
}

pub async fn read_files(dir: &Utf8Path) -> Vec<FileEntry> {
    let names: Vec<String> = data_file_names(dir)
        .into_iter()
        .filter(|name| is_entry_name(name))
        .collect();
    let dir = Arc::new(dir.to_owned());
    let mut tasks = JoinSet::new();
    for (index, name) in names.iter().cloned().enumerate() {
        let dir = Arc::clone(&dir);
        tasks.spawn(async move {
            let text = match tokio::fs::read(dir.join(&name)).await {
                Err(source) => Err(source.to_string()),
                Ok(bytes) => String::from_utf8(bytes).map_err(|error| error.to_string()),
            };
            (index, FileEntry::from_text(name, text))
        });
    }
    let mut files: Vec<Option<FileEntry>> = names.iter().map(|_| None).collect();
    while let Some(joined) = tasks.join_next().await {
        if let Ok((index, file)) = joined {
            files[index] = Some(file);
        }
    }
    names
        .into_iter()
        .zip(files)
        .map(|(name, file)| {
            file.unwrap_or_else(|| FileEntry::from_text(name, Err("read task failed".to_owned())))
        })
        .collect()
}

pub async fn read_all(dir: &Utf8Path) -> Result<Vec<Entry>, Error> {
    let files = read_files(dir).await;
    let mut entries = Vec::with_capacity(files.len());
    let mut skipped: Vec<String> = Vec::new();
    let mut newer = false;
    for file in files {
        newer |= file.newer_schema;
        match file.outcome {
            Ok(entry) => entries.push(entry),
            Err(_) => skipped.push(file.file),
        }
    }
    skipped.extend(stray_files(dir));
    skipped.sort();
    if newer {
        return Err(Error::UnsupportedEntries {
            count: skipped.len(),
            files: skipped.join(", "),
        });
    }
    if !skipped.is_empty() {
        eprintln!(
            "skipped {} file(s) that are not usable entries: {}; run `check` for details",
            skipped.len(),
            skipped.join(", ")
        );
    }
    Ok(entries)
}

pub async fn find_entry(dir: &Utf8Path, id: &str) -> Result<Entry, Error> {
    let path = entry_path(dir, id)?;
    if !path.exists() {
        return Err(Error::UnknownId { id: id.to_owned() });
    }
    let parsed = tokio::fs::read_to_string(&path)
        .await
        .ok()
        .and_then(|text| parse_entry(&text).ok());
    parsed.ok_or_else(|| Error::NotUsable { id: id.to_owned() })
}

pub async fn write_atomic(path: &Utf8Path, text: &str) -> Result<(), Error> {
    let name = path.file_name().unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.{TEMP_MARK}-{}", std::process::id()));
    tokio::fs::write(&temp, text)
        .await
        .map_err(|source| Error::Io {
            path: temp.clone(),
            source,
        })?;
    tokio::fs::rename(&temp, path)
        .await
        .map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })
}

pub async fn write_entry(dir: &Utf8Path, entry: &Entry) -> Result<Entry, Error> {
    let sealed = entry.clone().sealed();
    let path = entry_path(dir, sealed.id.as_str())?;
    debug!(%path, "write entry");
    write_atomic(&path, &render_entry(&sealed)?).await?;
    Ok(sealed)
}

pub fn new_id(taken: &HashSet<String>) -> Result<EntryId, Error> {
    loop {
        let mut bytes = [0u8; ID_BYTES];
        getrandom::fill(&mut bytes).map_err(|e| Error::Io {
            path: Utf8PathBuf::from("random"),
            source: std::io::Error::other(e.to_string()),
        })?;
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        if !taken.contains(&id) {
            return Ok(EntryId::new(id));
        }
    }
}
