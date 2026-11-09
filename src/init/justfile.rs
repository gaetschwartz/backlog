use camino::Utf8Path;

use super::change::{Change, FeaturePlan, SkipReason};
use super::error::InitError;
use super::files::{self, FileMode};

pub const MODULE_FILE: &str = "backlog.Justfile";
pub const MODULE_TEXT: &str = include_str!("../../backlog.Justfile");
pub const ROOT_JUSTFILE_NAMES: [&str; 3] = ["justfile", "Justfile", ".justfile"];
const MODULE_NAME: &str = "backlog";
const MOD_KEYWORD: &str = "mod";
const DEFAULT_QUOTE: char = '\'';

#[derive(Debug, PartialEq, Eq)]
struct ModLine<'a> {
    indent: &'a str,
    name: &'a str,
    quote: Option<char>,
    path: Option<&'a str>,
}

fn parse_mod_line(line: &str) -> Option<ModLine<'_>> {
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    let rest = body.strip_prefix(MOD_KEYWORD)?;
    let rest = rest.strip_prefix('?').unwrap_or(rest);
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let name_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let (name, after) = rest.split_at(name_end);
    let after = after.trim_start();
    let quote = after.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let path = quote.and_then(|quote| {
        let inner = &after[quote.len_utf8()..];
        inner.find(quote).map(|end| &inner[..end])
    });
    Some(ModLine {
        indent,
        name,
        quote,
        path,
    })
}

fn module_line(quote: char, backlog_rel: &str) -> String {
    format!(
        "{MOD_KEYWORD} {MODULE_NAME} {quote}{}{quote}",
        module_path(backlog_rel)
    )
}

pub fn module_path(backlog_rel: &str) -> String {
    if backlog_rel.is_empty() || backlog_rel == "." {
        MODULE_FILE.to_owned()
    } else {
        format!("{backlog_rel}/{MODULE_FILE}")
    }
}

fn is_legacy_path(path: &str) -> bool {
    path == MODULE_FILE || path.ends_with(&format!("/{MODULE_FILE}"))
}

enum Edit {
    Keep,
    Skip,
    Replace { index: usize, line: String },
    Append { line: String },
}

fn decide(lines: &[&str], backlog_rel: &str, replace_legacy: bool) -> Edit {
    let wanted = module_path(backlog_rel);
    let mut quote = None;
    for (index, line) in lines.iter().enumerate() {
        let Some(parsed) = parse_mod_line(line) else {
            continue;
        };
        if parsed.name != MODULE_NAME {
            quote = quote.or(parsed.quote);
            continue;
        }
        return match parsed.path {
            Some(path) if path == wanted => Edit::Keep,
            Some(path) if replace_legacy && is_legacy_path(path) => Edit::Replace {
                index,
                line: format!(
                    "{}{}",
                    parsed.indent,
                    module_line(parsed.quote.unwrap_or(DEFAULT_QUOTE), backlog_rel)
                ),
            },
            _ => Edit::Skip,
        };
    }
    Edit::Append {
        line: module_line(quote.unwrap_or(DEFAULT_QUOTE), backlog_rel),
    }
}

fn apply_edit(text: &str, edit: Edit) -> Option<String> {
    match edit {
        Edit::Keep | Edit::Skip => None,
        Edit::Append { line } => {
            let mut out = String::with_capacity(text.len() + line.len() + 2);
            out.push_str(text);
            if !text.is_empty() && !text.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&line);
            out.push('\n');
            Some(out)
        }
        Edit::Replace { index, line } => {
            let mut out = String::with_capacity(text.len() + line.len());
            for (position, original) in text.split_inclusive('\n').enumerate() {
                if position == index {
                    out.push_str(&line);
                    out.push_str(&original[original.trim_end_matches(['\r', '\n']).len()..]);
                } else {
                    out.push_str(original);
                }
            }
            Some(out)
        }
    }
}

pub fn plan(
    root: &Utf8Path,
    backlog_rel: &str,
    replace_legacy: bool,
) -> Result<FeaturePlan, InitError> {
    let existing_name = ROOT_JUSTFILE_NAMES
        .iter()
        .find(|name| root.join(name).is_file());
    let justfile = root.join(existing_name.copied().unwrap_or(ROOT_JUSTFILE_NAMES[0]));
    let text = files::read_optional(&justfile)?;
    let current = text.as_deref().unwrap_or_default();
    let lines: Vec<&str> = current.lines().collect();
    let edit = decide(&lines, backlog_rel, replace_legacy);
    if matches!(edit, Edit::Skip) {
        return Ok(FeaturePlan::skipped(SkipReason::OtherBacklogModule));
    }

    let module_file = if backlog_rel.is_empty() || backlog_rel == "." {
        root.join(MODULE_FILE)
    } else {
        root.join(backlog_rel).join(MODULE_FILE)
    };
    let mut changes = Vec::with_capacity(2);
    let existing_module = files::read_optional(&module_file)?;
    if existing_module.as_deref() != Some(MODULE_TEXT) {
        changes.push(Change::write(
            &module_file,
            MODULE_TEXT.to_owned(),
            FileMode::Regular,
            existing_module.is_some(),
        ));
    }
    if let Some(updated) = apply_edit(current, edit) {
        changes.push(Change::write(
            &justfile,
            updated,
            FileMode::Regular,
            text.is_some(),
        ));
    }
    Ok(FeaturePlan::with_changes(changes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_and_optional_mods() {
        let parsed = parse_mod_line("  mod? docs \"docs/mod.just\"");
        assert_eq!(
            parsed,
            Some(ModLine {
                indent: "  ",
                name: "docs",
                quote: Some('"'),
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
    fn appends_in_the_quote_style_of_existing_mods() {
        let edit = decide(&["mod docs \"docs/mod.just\""], "backlog", false);
        assert!(
            matches!(edit, Edit::Append { line } if line == "mod backlog \"backlog/backlog.Justfile\"")
        );
    }

    #[test]
    fn replaces_the_vendored_line_only_when_asked() {
        let lines = ["mod backlog 'tools/backlog-nu/backlog.Justfile'"];
        assert!(matches!(decide(&lines, "backlog", false), Edit::Skip));
        let edit = decide(&lines, "backlog", true);
        let Edit::Replace { index, line } = edit else {
            panic!("expected a replacement")
        };
        assert_eq!(
            (index, line.as_str()),
            (0, "mod backlog 'backlog/backlog.Justfile'")
        );
    }
}
