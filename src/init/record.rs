use camino::Utf8Path;
use toml_edit::{DocumentMut, Item, Table, value};

use super::change::{Change, FeaturePlan};
use super::error::InitError;
use super::files::{self, FileMode};
use crate::config::{Config, Install};
use crate::dir::CONFIG_FILE;
use crate::error::Error;
use crate::version::Version;
use crate::vocab::Vocabulary;

const KEY_INSTALL: &str = "install";
const KEY_MIN_VERSION: &str = "min_version";
const KEY_GIT_HOOK: &str = "git_hook";
const KEY_CLAUDE_HOOK: &str = "claude_hook";
const KEY_SKILL: &str = "skill";

pub struct TagSetup {
    pub tags: Vec<String>,
    pub required: usize,
}

fn install_pairs(install: &Install) -> [(&'static str, bool); 3] {
    [
        (KEY_GIT_HOOK, install.git_hook),
        (KEY_CLAUDE_HOOK, install.claude_hook),
        (KEY_SKILL, install.skill),
    ]
}

fn set_install(doc: &mut DocumentMut, install: &Install) {
    if let Some(Item::Table(table)) = doc.get_mut(KEY_INSTALL) {
        for (key, enabled) in install_pairs(install) {
            table[key] = value(enabled);
        }
        return;
    }
    let mut table = Table::new();
    for (key, enabled) in install_pairs(install) {
        table[key] = value(enabled);
    }
    doc[KEY_INSTALL] = Item::Table(table);
}

pub fn plan(
    dir: &Utf8Path,
    install: &Install,
    min_version: Version,
    tags_if_new: Option<&TagSetup>,
    raise_min_version: bool,
) -> Result<FeaturePlan, Error> {
    let path = dir.join(CONFIG_FILE);
    let Some(text) =
        files::read_optional(&path).map_err(|e| Error::wrap("cannot read the config", e))?
    else {
        let Some(setup) = tags_if_new else {
            return Err(Error::MissingConfig { path });
        };
        let vocabulary =
            (!setup.tags.is_empty()).then(|| Vocabulary::from_names(setup.tags.iter().cloned()));
        let mut config = Config::new(vocabulary, setup.required, min_version);
        let problems = config.problems();
        if !problems.is_empty() {
            return Err(Error::ConfigInvalid {
                label: "the tags".to_owned(),
                problems,
            });
        }
        config.install = Some(install.clone());
        let detail = if setup.tags.is_empty() {
            format!("free tags, {} required", setup.required)
        } else {
            format!(
                "tags: {}, {} required",
                setup.tags.join(", "),
                setup.required
            )
        };
        let change = Change::write(&path, config.render()?, FileMode::Regular, false);
        return Ok(FeaturePlan::with_changes(vec![change]).with_detail(detail));
    };
    let config = Config::parse(&text, path.as_str())?;
    let installed = config.install.as_ref() == Some(install);
    let versioned = match config.required_version() {
        Some(recorded) => !raise_min_version || recorded >= min_version,
        None => false,
    };
    if installed && versioned {
        return Ok(FeaturePlan::up_to_date());
    }
    let mut doc: DocumentMut = text.parse().map_err(|source| {
        Error::wrap(
            "cannot edit the config",
            InitError::ConfigEdit {
                path: path.clone(),
                source,
            },
        )
    })?;
    if !installed {
        set_install(&mut doc, install);
    }
    if !versioned {
        doc[KEY_MIN_VERSION] = value(min_version.to_string());
    }
    let change = Change::write(&path, doc.to_string(), FileMode::Regular, true);
    Ok(FeaturePlan::with_changes(vec![change]))
}
