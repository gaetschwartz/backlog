use camino::{Utf8Path, Utf8PathBuf};

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files;
use crate::fingerprint::sha256_hex;

pub const MODULE_FILE: &str = "backlog.Justfile";
pub const ROOT_JUSTFILE_NAMES: [&str; 3] = ["justfile", "Justfile", ".justfile"];
const MODULE_NAME: &str = "backlog";
const MOD_KEYWORD: &str = "mod";

/// SHA-256 of every `backlog.Justfile` text backlog ever installed, line endings normalized to LF.
const KNOWN_MODULE_HASHES: [&str; 6] = [
    "6e69e32f727bdd62fcbef0a9844e8b63c3828cde58eed130cad7d3a558ff4ed8",
    "6eac938bd3a71fe39dce086aadd10fa98eed857b97505ad947cbfc59ee638bf3",
    "b014cc93012a497bcef050ec965911ec14246f077a6925340297631d4f7b97ca",
    "b6f12dd145d45cc2fb7a42de6ad20e333b78a294599e2dd06144cc62992ca41a",
    "d26ae572267c165a3cc06bc83f0b7e7f801f6df03e78abf858f250e563d6f9a6",
    "eae8e6cbf79fa4f9375dc9c733ab2dba3ceb06426abda35f61bf38ea16153a75",
];

#[derive(Debug, PartialEq, Eq)]
struct ModLine<'a> {
    name: &'a str,
    path: Option<&'a str>,
}

fn parse_mod_line(line: &str) -> Option<ModLine<'_>> {
    let rest = line.trim_start().strip_prefix(MOD_KEYWORD)?;
    let rest = rest.strip_prefix('?').unwrap_or(rest);
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let name_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let (name, after) = rest.split_at(name_end);
    let after = after.trim_start();
    let path = after
        .chars()
        .next()
        .filter(|c| matches!(c, '\'' | '"'))
        .and_then(|quote| {
            let inner = &after[quote.len_utf8()..];
            inner.find(quote).map(|end| &inner[..end])
        });
    Some(ModLine { name, path })
}

pub fn module_path(backlog_rel: &str) -> String {
    if backlog_rel.is_empty() || backlog_rel == "." {
        MODULE_FILE.to_owned()
    } else {
        format!("{backlog_rel}/{MODULE_FILE}")
    }
}

fn is_known_module(text: &str) -> bool {
    let normalized = text.replace("\r\n", "\n");
    KNOWN_MODULE_HASHES.contains(&sha256_hex(normalized.as_bytes()).as_str())
}

fn targets_module(path: &str, wanted: &str, any_module: bool) -> bool {
    path == wanted || (any_module && path.ends_with(&format!("/{MODULE_FILE}")))
}

fn without_mod_line(text: &str, wanted: &str, any_module: bool) -> Option<String> {
    let mut removed = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let ours = !removed
            && parse_mod_line(line).is_some_and(|parsed| {
                parsed.name == MODULE_NAME
                    && parsed
                        .path
                        .is_some_and(|path| targets_module(path, wanted, any_module))
            });
        if ours {
            removed = true;
        } else {
            out.push_str(line);
        }
    }
    removed.then_some(out)
}

/// What removing the obsolete Justfile module would do.
#[derive(Debug)]
pub enum Removal {
    Absent,
    Foreign { module: Utf8PathBuf },
    Remove { module: String, plan: FeaturePlan },
}

/// Plans the removal of the Justfile module and its `mod backlog` line. The module goes only when its
/// text is one backlog installed; `any_module` also drops a `mod backlog` line naming a vendored copy.
pub fn plan_removal(
    root: &Utf8Path,
    backlog_rel: &str,
    any_module: bool,
) -> Result<Removal, InitError> {
    let wanted = module_path(backlog_rel);
    let module_file = root.join(&wanted);
    let module = files::read_optional(&module_file)?;
    if module.as_deref().is_some_and(|text| !is_known_module(text)) {
        return Ok(Removal::Foreign {
            module: module_file,
        });
    }
    let mut changes = Vec::with_capacity(2);
    if module.is_some() {
        changes.push(Change::remove(&module_file));
    }
    for name in ROOT_JUSTFILE_NAMES {
        let justfile = root.join(name);
        let Some(text) = files::read_optional(&justfile)? else {
            continue;
        };
        if let Some(rest) = without_mod_line(&text, &wanted, any_module) {
            changes.push(if rest.trim().is_empty() {
                Change::remove(&justfile)
            } else {
                Change::write(&justfile, rest, files::FileMode::Regular, true)
            });
        }
        break;
    }
    if changes.is_empty() {
        return Ok(Removal::Absent);
    }
    Ok(Removal::Remove {
        module: wanted,
        plan: FeaturePlan::with_changes(changes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_and_optional_mods() {
        assert_eq!(
            parse_mod_line("  mod? docs \"docs/mod.just\""),
            Some(ModLine {
                name: "docs",
                path: Some("docs/mod.just")
            })
        );
        assert_eq!(parse_mod_line("modules := 1"), None);
        assert_eq!(
            parse_mod_line("mod backlog").map(|line| line.path),
            Some(None)
        );
    }

    #[test]
    fn drops_only_the_line_naming_the_module() {
        let text = "mod docs 'docs/mod.just'\nmod backlog 'backlog/backlog.Justfile'\nset quiet\n";
        assert_eq!(
            without_mod_line(text, "backlog/backlog.Justfile", false).as_deref(),
            Some("mod docs 'docs/mod.just'\nset quiet\n")
        );
        let vendored = "mod backlog 'tools/backlog-nu/backlog.Justfile'\n";
        assert_eq!(
            without_mod_line(vendored, "backlog/backlog.Justfile", false),
            None
        );
        assert_eq!(
            without_mod_line(vendored, "backlog/backlog.Justfile", true).as_deref(),
            Some("")
        );
    }

    #[test]
    fn recognizes_installed_texts_with_either_line_ending() {
        let text = "set quiet\n";
        assert!(!is_known_module(text));
        let current = include_str!("../../tests/fixtures/backlog.Justfile");
        assert!(is_known_module(current));
        assert!(is_known_module(&current.replace('\n', "\r\n")));
    }
}
