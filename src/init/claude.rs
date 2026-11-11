use camino::Utf8Path;

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files::{self, FileMode};
use super::json::Json;

pub const SETTINGS_REL: &str = ".claude/settings.json";

const KEY_HOOKS: &str = "hooks";
const KEY_MATCHER: &str = "matcher";
const KEY_TYPE: &str = "type";
const KEY_COMMAND: &str = "command";
const TYPE_COMMAND: &str = "command";

macro_rules! fail_open_command {
    ($mode:literal) => {
        concat!(
            "command -v backlog >/dev/null 2>&1 || { echo \"backlog: not installed; the backlog hook is skipped ",
            "(install: https://github.com/gaetschwartz/backlog#install)\" >&2; exit 0; }; exec backlog hook ",
            $mode
        )
    };
}

pub const PRE_COMMAND: &str = fail_open_command!("pre");
pub const POST_COMMAND: &str = fail_open_command!("post");

const LEGACY_COMMAND_PARTS: [&str; 2] = ["backlog-nu/hooks/claude.nu", "tools/backlog-nu"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
}

impl HookEvent {
    pub const fn key(self) -> &'static str {
        match self {
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HookSpec {
    pub event: HookEvent,
    pub matcher: &'static str,
    pub command: &'static str,
}

pub const HOOKS: [HookSpec; 2] = [
    HookSpec {
        event: HookEvent::PreToolUse,
        matcher: "*",
        command: PRE_COMMAND,
    },
    HookSpec {
        event: HookEvent::PostToolUse,
        matcher: ".*",
        command: POST_COMMAND,
    },
];

fn is_legacy_command(command: &str) -> bool {
    LEGACY_COMMAND_PARTS
        .iter()
        .any(|part| command.contains(part))
}

fn group_hooks(group: &mut Json) -> Option<&mut Vec<Json>> {
    match group.get_mut(KEY_HOOKS)? {
        Json::Array(items) => Some(items),
        _ => None,
    }
}

fn remove_legacy(hooks: &mut Json) -> bool {
    let Json::Object(events) = hooks else {
        return false;
    };
    let mut changed = false;
    for (_, groups) in events.iter_mut() {
        let Json::Array(groups) = groups else {
            continue;
        };
        let mut kept = Vec::with_capacity(groups.len());
        for mut group in groups.drain(..) {
            let removed = group_hooks(&mut group).map_or(0, |entries| {
                let before = entries.len();
                entries.retain(|entry| {
                    !entry
                        .get(KEY_COMMAND)
                        .and_then(Json::as_str)
                        .is_some_and(is_legacy_command)
                });
                before - entries.len()
            });
            let emptied = removed > 0
                && matches!(group.get(KEY_HOOKS), Some(Json::Array(entries)) if entries.is_empty());
            changed |= removed > 0;
            if !emptied {
                kept.push(group);
            }
        }
        *groups = kept;
    }
    changed
}

fn group_has_command(group: &Json, command: &str) -> bool {
    matches!(
        group.get(KEY_HOOKS),
        Some(Json::Array(entries))
            if entries.iter().any(|entry| entry.get(KEY_COMMAND).and_then(Json::as_str) == Some(command))
    )
}

fn new_group(spec: &HookSpec) -> Json {
    Json::object([
        (KEY_MATCHER, Json::string(spec.matcher)),
        (
            KEY_HOOKS,
            Json::Array(vec![Json::object([
                (KEY_TYPE, Json::string(TYPE_COMMAND)),
                (KEY_COMMAND, Json::string(spec.command)),
            ])]),
        ),
    ])
}

fn shape(path: &Utf8Path, at: &str) -> InitError {
    InitError::SettingsShape {
        path: path.to_owned(),
        at: at.to_owned(),
    }
}

fn add_hook(root: &mut Json, spec: &HookSpec, path: &Utf8Path) -> Result<bool, InitError> {
    let Json::Object(pairs) = root else {
        return Err(InitError::SettingsNotObject {
            path: path.to_owned(),
        });
    };
    if !pairs.iter().any(|(key, _)| key == KEY_HOOKS) {
        pairs.push((KEY_HOOKS.to_owned(), Json::Object(Vec::new())));
    }
    let Some(Json::Object(events)) = root.get_mut(KEY_HOOKS) else {
        return Err(shape(path, KEY_HOOKS));
    };
    let event = spec.event.key();
    if !events.iter().any(|(key, _)| key == event) {
        events.push((event.to_owned(), Json::Array(Vec::new())));
    }
    let Some((_, Json::Array(groups))) = events.iter_mut().find(|(key, _)| key == event) else {
        return Err(shape(path, event));
    };
    let Some(index) = groups
        .iter()
        .position(|group| group_has_command(group, spec.command))
    else {
        groups.push(new_group(spec));
        return Ok(true);
    };
    let Some(group) = groups.get_mut(index) else {
        return Ok(false);
    };
    if group.get(KEY_MATCHER).and_then(Json::as_str) == Some(spec.matcher) {
        return Ok(false);
    }
    if group_hooks(group).is_some_and(|entries| entries.len() == 1) {
        set_matcher(group, spec.matcher);
    } else {
        if let Some(entries) = group_hooks(group) {
            entries.retain(|entry| {
                entry.get(KEY_COMMAND).and_then(Json::as_str) != Some(spec.command)
            });
        }
        groups.push(new_group(spec));
    }
    Ok(true)
}

fn set_matcher(group: &mut Json, matcher: &str) {
    match group.get_mut(KEY_MATCHER) {
        Some(slot) => *slot = Json::string(matcher),
        None => {
            if let Json::Object(pairs) = group {
                pairs.insert(0, (KEY_MATCHER.to_owned(), Json::string(matcher)));
            }
        }
    }
}

pub fn merge(
    text: Option<&str>,
    path: &Utf8Path,
    remove_legacy_entries: bool,
) -> Result<Option<String>, InitError> {
    let mut root = match text.filter(|text| !text.trim().is_empty()) {
        Some(text) => {
            serde_json::from_str::<Json>(text).map_err(|source| InitError::SettingsParse {
                path: path.to_owned(),
                source,
            })?
        }
        None => Json::Object(Vec::new()),
    };
    if !matches!(root, Json::Object(_)) {
        return Err(InitError::SettingsNotObject {
            path: path.to_owned(),
        });
    }
    let mut changed = false;
    if remove_legacy_entries {
        if let Some(hooks) = root.get_mut(KEY_HOOKS) {
            changed |= remove_legacy(hooks);
        }
    }
    for spec in &HOOKS {
        changed |= add_hook(&mut root, spec, path)?;
    }
    if !changed {
        return Ok(None);
    }
    let mut rendered = serde_json::to_string_pretty(&root)
        .map_err(|source| InitError::SettingsWrite { source })?;
    rendered.push('\n');
    Ok(Some(rendered))
}

pub fn plan(settings: &Utf8Path, remove_legacy_entries: bool) -> Result<FeaturePlan, InitError> {
    let existing = files::read_optional(settings)?;
    Ok(
        match merge(existing.as_deref(), settings, remove_legacy_entries)? {
            None => FeaturePlan::up_to_date(),
            Some(text) => FeaturePlan::with_changes(vec![Change::write(
                settings,
                text,
                FileMode::Regular,
                existing.is_some(),
            )]),
        },
    )
}
