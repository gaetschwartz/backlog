use camino::Utf8Path;

use crate::error::Error;
use crate::store::{check_id, entry_ids_on_disk};

pub const MIN_PREFIX: usize = 3;

/// Resolves `input` against `known`: an exact match, then a case-insensitive one, then a unique prefix of at least [`MIN_PREFIX`] characters.
pub fn resolve_in(known: &[String], input: &str) -> Result<String, Error> {
    check_id(input)?;
    if let Some(exact) = known.iter().find(|id| id.as_str() == input) {
        return Ok(exact.clone());
    }
    let folded = input.to_lowercase();
    let same: Vec<&String> = known
        .iter()
        .filter(|id| id.to_lowercase() == folded)
        .collect();
    match same.as_slice() {
        [only] => return Ok((*only).clone()),
        [] => {}
        several => return Err(ambiguous(input, several)),
    }
    if input.chars().count() < MIN_PREFIX {
        return Err(Error::IdPrefixTooShort {
            prefix: input.to_owned(),
            min: MIN_PREFIX,
        });
    }
    let matching: Vec<&String> = known
        .iter()
        .filter(|id| id.to_lowercase().starts_with(&folded))
        .collect();
    match matching.as_slice() {
        [] => Err(Error::UnknownId {
            id: input.to_owned(),
        }),
        [only] => Ok((*only).clone()),
        several => Err(ambiguous(input, several)),
    }
}

fn ambiguous(prefix: &str, matches: &[&String]) -> Error {
    Error::AmbiguousId {
        prefix: prefix.to_owned(),
        matches: matches
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// Resolves one id against the entry files of `dir`; the result is the canonical file-name id.
pub fn resolve(dir: &Utf8Path, input: &str) -> Result<String, Error> {
    resolve_in(&entry_ids_on_disk(dir), input)
}

/// Resolves every id, dropping repeats, failing on the first one that does not resolve.
pub fn resolve_all(dir: &Utf8Path, inputs: &[String]) -> Result<Vec<String>, Error> {
    let known = entry_ids_on_disk(dir);
    let mut resolved: Vec<String> = Vec::with_capacity(inputs.len());
    for input in inputs {
        let id = resolve_in(&known, input)?;
        if !resolved.contains(&id) {
            resolved.push(id);
        }
    }
    Ok(resolved)
}

/// Like [`resolve_all`], but a value matching no entry is kept as given so validation can name it.
pub fn resolve_blockers(dir: &Utf8Path, inputs: &[String]) -> Result<Vec<String>, Error> {
    let known = entry_ids_on_disk(dir);
    let mut resolved: Vec<String> = Vec::with_capacity(inputs.len());
    for input in inputs {
        let id = match resolve_in(&known, input) {
            Ok(id) => id,
            Err(Error::UnknownId { .. } | Error::InvalidId { .. }) => input.clone(),
            Err(other) => return Err(other),
        };
        if !resolved.contains(&id) {
            resolved.push(id);
        }
    }
    Ok(resolved)
}
