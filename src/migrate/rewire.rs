use camino::{Utf8Path, Utf8PathBuf};

use crate::config::Install;
use crate::error::Error;
use crate::init::{
    Outcome, SkipReason, ensure_justfile_mod, install_git_hook, merge_claude_hooks,
    write_install_record, write_skill,
};
use crate::migrate::legacy::LegacyConfig;
use crate::repo::Repo;
use crate::version::Version;

const SETTINGS_REL: &str = ".claude/settings.json";
const SKILL_LINK_REL: &str = ".claude/skills/backlog";
const LEGACY_HOOK_MARKER: &str = "backlog-nu managed pre-commit hook";
const LEGACY_SETTINGS_MARKER: &str = "backlog-nu/hooks/claude.nu";
const LEGACY_MODULE_FILE: &str = "backlog.Justfile";
const LEGACY_CLI: &str = "nu/cli.nu";
const PERMISSION_MARKER: &str = "just backlog";
const JUSTFILE_NAMES: [&str; 3] = ["justfile", "Justfile", ".justfile"];

struct Wiring {
    git_hook: bool,
    claude_hook: bool,
    skill: bool,
    justfile: bool,
}

async fn detect(repo: &Repo, legacy: Option<&LegacyConfig>) -> Result<Wiring, Error> {
    let recorded = legacy.and_then(|l| l.install.as_ref());
    let root = repo.root();
    let hooks = repo
        .git
        .out(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"])
        .await?;
    let hook = Utf8PathBuf::from(hooks.trim()).join("pre-commit");
    let hook_present = std::fs::read_to_string(&hook).is_ok_and(|t| t.contains(LEGACY_HOOK_MARKER));
    let settings_present = std::fs::read_to_string(root.join(SETTINGS_REL))
        .is_ok_and(|t| t.contains(LEGACY_SETTINGS_MARKER));
    let skill_present = std::fs::symlink_metadata(root.join(SKILL_LINK_REL))
        .is_ok_and(|m| m.file_type().is_symlink());
    let justfile_present = JUSTFILE_NAMES.iter().any(|name| {
        std::fs::read_to_string(root.join(name))
            .is_ok_and(|t| t.lines().any(|l| l.trim_start().starts_with("mod backlog")))
    });
    Ok(Wiring {
        git_hook: recorded.is_some_and(|i| i.git_hook) || hook_present,
        claude_hook: recorded.is_some_and(|i| i.claude_hook) || settings_present,
        skill: recorded.is_some_and(|i| i.skill) || skill_present,
        justfile: recorded.is_some_and(|i| i.justfile) || justfile_present,
    })
}

fn describe(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Changed => "updated",
        Outcome::AlreadyUpToDate => "already up to date",
        Outcome::Skipped(SkipReason::Disabled) => "skipped",
        Outcome::Skipped(SkipReason::OtherBacklogModule) => {
            "skipped (another backlog module is declared)"
        }
    }
}

fn module_path_from_justfile(root: &Utf8Path) -> Option<String> {
    JUSTFILE_NAMES.iter().find_map(|name| {
        let text = std::fs::read_to_string(root.join(name)).ok()?;
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with("mod backlog"))?;
        let quote = line.find(['\'', '"'])?;
        let rest = &line[quote + 1..];
        let end = rest.find(['\'', '"'])?;
        Some(
            rest[..end]
                .strip_suffix(LEGACY_MODULE_FILE)?
                .trim_end_matches('/')
                .to_owned(),
        )
    })
}

fn vendored_path(root: &Utf8Path, legacy: Option<&LegacyConfig>) -> Option<Utf8PathBuf> {
    let recorded = legacy
        .and_then(|l| l.install.as_ref())
        .map(|i| i.path.clone())
        .filter(|p| !p.is_empty());
    let path = &recorded.or_else(|| module_path_from_justfile(root))?;
    let relative = Utf8Path::new(path);
    let safe = !path.is_empty()
        && relative.is_relative()
        && relative
            .components()
            .all(|c| matches!(c, camino::Utf8Component::Normal(_)));
    safe.then(|| root.join(relative))
}

pub async fn report_plan(
    repo: &Repo,
    legacy: Option<&LegacyConfig>,
    remove_vendored: bool,
) -> Result<(), Error> {
    let wiring = detect(repo, legacy).await?;
    for (label, on) in [
        ("git pre-commit hook", wiring.git_hook),
        ("Claude Code hooks", wiring.claude_hook),
        ("Claude Code skill", wiring.skill),
        ("justfile module", wiring.justfile),
    ] {
        if on {
            println!("would rewire the {label}");
        }
    }
    if remove_vendored {
        if let Some(path) = vendored_path(repo.root(), legacy) {
            println!("would remove the vendored directory {path}");
        }
    }
    Ok(())
}

pub async fn apply(
    repo: &Repo,
    legacy: Option<&LegacyConfig>,
    remove_vendored: bool,
) -> Result<(), Error> {
    let wiring = detect(repo, legacy).await?;
    let root = repo.root();
    let vendored = vendored_path(root, legacy);
    if wiring.git_hook {
        println!(
            "git pre-commit hook: {}",
            describe(&install_git_hook(root, &repo.rel, true).await?)
        );
    }
    if wiring.claude_hook {
        println!(
            "Claude Code hooks: {}",
            describe(&merge_claude_hooks(&root.join(SETTINGS_REL), true)?)
        );
    }
    if wiring.skill {
        println!("Claude Code skill: {}", describe(&write_skill(root, true)?));
    }
    if wiring.justfile {
        println!(
            "justfile module: {}",
            describe(&ensure_justfile_mod(root, &repo.rel, true)?)
        );
    }
    let install = Install {
        git_hook: wiring.git_hook,
        claude_hook: wiring.claude_hook,
        skill: wiring.skill,
        justfile: wiring.justfile,
    };
    write_install_record(&repo.dir, &install, Version::current())?;
    if std::fs::read_to_string(root.join(SETTINGS_REL)).is_ok_and(|t| t.contains(PERMISSION_MARKER))
    {
        println!(
            "note: {SETTINGS_REL} still has permission rules naming `just backlog`; change them to `backlog`"
        );
    }
    if remove_vendored {
        match vendored {
            Some(path)
                if path.join(LEGACY_MODULE_FILE).is_file() && path.join(LEGACY_CLI).is_file() =>
            {
                tokio::fs::remove_dir_all(&path)
                    .await
                    .map_err(|source| Error::Io {
                        path: path.clone(),
                        source,
                    })?;
                println!("removed the vendored directory {path}");
            }
            Some(path) => {
                println!("not removing {path}: it does not look like a vendored backlog-nu")
            }
            None => println!("no vendored directory is recorded"),
        }
    }
    Ok(())
}
