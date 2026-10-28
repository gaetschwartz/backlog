use std::io;

use camino::Utf8PathBuf;

use crate::error::Hint;

#[oopsie::oopsie]
pub enum InitError {
    #[oopsie("refusing to write through a symlink")]
    Linked { path: Utf8PathBuf },
    #[oopsie("refusing to chain the existing hook")]
    ChainTaken {
        hook: Utf8PathBuf,
        chained: Utf8PathBuf,
    },
    #[oopsie("cannot parse the settings file")]
    SettingsParse {
        path: Utf8PathBuf,
        source: serde_json::Error,
    },
    #[oopsie("the settings file is not a JSON object")]
    SettingsNotObject { path: Utf8PathBuf },
    #[oopsie("the settings file has an unexpected shape")]
    SettingsShape { path: Utf8PathBuf, at: String },
    #[oopsie("cannot write the settings file")]
    SettingsWrite { source: serde_json::Error },
    #[oopsie("the skill file is not managed by backlog")]
    ForeignSkill { path: Utf8PathBuf },
    #[oopsie("cannot edit the config")]
    ConfigEdit {
        path: Utf8PathBuf,
        source: toml_edit::TomlError,
    },
    #[oopsie("stdin is not a terminal")]
    NotInteractive { question: String },
    #[oopsie("the input ended before the question was answered")]
    InputClosed,
    #[oopsie("{path}: input/output error")]
    Io {
        path: Utf8PathBuf,
        source: io::Error,
    },
}

impl Hint for InitError {
    fn hints(&self) -> Vec<String> {
        match self {
            Self::Linked { path } => vec![format!(
                "replace the symlink {path} with a regular file or remove it; its target was left untouched"
            )],
            Self::ChainTaken { hook, chained } => vec![format!(
                "move or delete {chained}, then run again; the existing {hook} was left untouched"
            )],
            Self::SettingsParse { path, .. } => vec![format!("fix {path}; it was left untouched")],
            Self::SettingsNotObject { path } => vec![format!("{path} was left untouched")],
            Self::SettingsShape { path, at } => vec![format!(
                "{at} in {path} has another type than expected; the file was left untouched"
            )],
            Self::ForeignSkill { path } => vec![format!(
                "{path} was left untouched; pass --force-skill to overwrite it, or move it away"
            )],
            Self::NotInteractive { .. } => {
                vec!["pass --yes to take the defaults, or give the answer as a flag".to_owned()]
            }
            Self::SettingsWrite { .. }
            | Self::ConfigEdit { .. }
            | Self::InputClosed
            | Self::Io { .. } => Vec::new(),
        }
    }
}
