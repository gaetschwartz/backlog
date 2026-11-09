pub mod change;
pub mod claude;
pub mod error;
pub mod files;
pub mod git_hook;
pub mod json;
pub mod justfile;
pub mod prompt;
pub mod record;
pub mod refresh;
pub mod skill;
pub mod style;

use camino::{Utf8Path, Utf8PathBuf};

pub use self::change::{Change, FeaturePlan, Outcome, SkipReason};
use self::prompt::Asker;
pub use self::prompt::{LinePrompter, Prompter};
use self::record::TagSetup;
pub use self::skill::SkillPolicy;
pub use self::style::Style;
use crate::config::{Config, Install};
use crate::dir::{self, CONFIG_FILE, DEFAULT_DIR_NAME};
use crate::error::Error;
use crate::git::{self, Git};
use crate::version::Version;
use crate::vocab::normalize_ordered;

const LABEL_GIT_HOOK: &str = "cannot install the git hook";
const LABEL_CLAUDE_HOOK: &str = "cannot update the Claude Code settings";
const LABEL_SKILL: &str = "cannot install the Claude Code skill";
const LABEL_JUSTFILE: &str = "cannot add the justfile module";
const LABEL_RECORD: &str = "cannot record the installation";
const LABEL_APPLY: &str = "cannot write the changes";

#[derive(clap::Args, Clone, Debug, Default)]
pub struct InitArgs {
    #[arg(long, value_delimiter = ',', value_name = "A,B")]
    pub tags: Option<Vec<String>>,
    #[arg(long, value_name = "N")]
    pub tags_required: Option<usize>,
    #[arg(long, value_name = "PATH")]
    pub dir: Option<Utf8PathBuf>,
    #[arg(long, overrides_with = "no_git_hook")]
    pub git_hook: bool,
    #[arg(long, overrides_with = "git_hook")]
    pub no_git_hook: bool,
    #[arg(long, overrides_with = "no_claude_hook")]
    pub claude_hook: bool,
    #[arg(long, overrides_with = "claude_hook")]
    pub no_claude_hook: bool,
    #[arg(long, overrides_with = "no_skill")]
    pub skill: bool,
    #[arg(long, overrides_with = "skill")]
    pub no_skill: bool,
    #[arg(long, overrides_with = "no_justfile")]
    pub justfile: bool,
    #[arg(long, overrides_with = "justfile")]
    pub no_justfile: bool,
    #[arg(long)]
    pub force_skill: bool,
    #[arg(short = 'y', long)]
    pub yes: bool,
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Config,
    GitHook,
    ClaudeHook,
    Skill,
    Justfile,
}

impl Feature {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::GitHook => "git hook",
            Self::ClaudeHook => "claude hook",
            Self::Skill => "skill",
            Self::Justfile => "justfile",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::GitHook => "git_hook",
            Self::ClaudeHook => "claude_hook",
            Self::Skill => "skill",
            Self::Justfile => "justfile",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Report {
    pub features: Vec<(Feature, Outcome)>,
    pub applied: bool,
}

fn explicit(on: bool, off: bool) -> Option<bool> {
    match (on, off) {
        (_, true) => Some(false),
        (true, false) => Some(true),
        (false, false) => None,
    }
}

fn apply_plan(plan: &FeaturePlan, label: &'static str) -> Result<Outcome, Error> {
    plan.apply().map_err(|source| Error::wrap(label, source))
}

fn planned<T>(result: Result<T, error::InitError>, label: &'static str) -> Result<T, Error> {
    result.map_err(|source| Error::wrap(label, source))
}

pub async fn hooks_dir(repo_root: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    let git = Git::new(repo_root.to_owned());
    let text = git
        .out(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"])
        .await?;
    Ok(Utf8PathBuf::from(text.trim()))
}

pub async fn plan_git_hook(
    repo_root: &Utf8Path,
    backlog_rel: &str,
    replace_legacy: bool,
) -> Result<FeaturePlan, Error> {
    let hooks = hooks_dir(repo_root).await?;
    planned(
        git_hook::plan(&hooks, backlog_rel, replace_legacy),
        LABEL_GIT_HOOK,
    )
}

pub async fn install_git_hook(
    repo_root: &Utf8Path,
    backlog_rel: &str,
    replace_legacy: bool,
) -> Result<Outcome, Error> {
    apply_plan(
        &plan_git_hook(repo_root, backlog_rel, replace_legacy).await?,
        LABEL_GIT_HOOK,
    )
}

pub fn plan_claude_hooks(
    settings_path: &Utf8Path,
    remove_legacy: bool,
) -> Result<FeaturePlan, Error> {
    planned(
        claude::plan(settings_path, remove_legacy),
        LABEL_CLAUDE_HOOK,
    )
}

pub fn merge_claude_hooks(settings_path: &Utf8Path, remove_legacy: bool) -> Result<Outcome, Error> {
    apply_plan(
        &plan_claude_hooks(settings_path, remove_legacy)?,
        LABEL_CLAUDE_HOOK,
    )
}

pub fn plan_skill(repo_root: &Utf8Path, policy: SkillPolicy) -> Result<FeaturePlan, Error> {
    planned(skill::plan(repo_root, policy), LABEL_SKILL)
}

pub fn write_skill(repo_root: &Utf8Path, replace_legacy_symlink: bool) -> Result<Outcome, Error> {
    let policy = SkillPolicy {
        replace_legacy_symlink,
        force: false,
    };
    apply_plan(&plan_skill(repo_root, policy)?, LABEL_SKILL)
}

pub fn plan_justfile_mod(
    repo_root: &Utf8Path,
    backlog_rel: &str,
    replace_legacy: bool,
) -> Result<FeaturePlan, Error> {
    planned(
        justfile::plan(repo_root, backlog_rel, replace_legacy),
        LABEL_JUSTFILE,
    )
}

pub fn ensure_justfile_mod(
    repo_root: &Utf8Path,
    backlog_rel: &str,
    replace_legacy: bool,
) -> Result<Outcome, Error> {
    apply_plan(
        &plan_justfile_mod(repo_root, backlog_rel, replace_legacy)?,
        LABEL_JUSTFILE,
    )
}

pub fn write_install_record(
    backlog_dir: &Utf8Path,
    install: &Install,
    min_version: Version,
) -> Result<Outcome, Error> {
    let plan = record::plan(backlog_dir, install, min_version, None)?;
    apply_plan(&plan, LABEL_RECORD)
}

fn io_error(path: &Utf8Path) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.to_owned();
    move |source| Error::Io { path, source }
}

fn within_root(root: &Utf8Path, candidate: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    let normalized = dir::lexical_normalize(candidate);
    match normalized.strip_prefix(root) {
        Ok(rel) if !rel.as_str().is_empty() => Ok(normalized),
        Ok(_) => Err(Error::usage_with_help(
            "the backlog directory cannot be the repository root",
            "pick a subdirectory, e.g. --dir backlog",
        )),
        Err(_) => Err(Error::usage_with_help(
            format!("{normalized} is outside the repository at {root}"),
            "the backlog directory must live inside the repository",
        )),
    }
}

fn resolve_dir(
    args: &InitArgs,
    cwd: &Utf8Path,
    root: &Utf8Path,
    asker: &mut Asker<'_>,
) -> Result<Utf8PathBuf, Error> {
    if let Some(flag) = &args.dir {
        return within_root(root, &cwd.join(flag));
    }
    if let Some(configured) = dir::configured_dir_from_env() {
        return within_root(root, &dir::backlog_dir(cwd, Some(&configured)));
    }
    let existing = cwd
        .ancestors()
        .take_while(|ancestor| ancestor.starts_with(root))
        .map(|ancestor| ancestor.join(DEFAULT_DIR_NAME))
        .find(|candidate| candidate.join(CONFIG_FILE).is_file());
    if let Some(found) = existing {
        return Ok(found);
    }
    let answer = asker.text(
        "Backlog directory, relative to the repository root",
        DEFAULT_DIR_NAME,
    )?;
    within_root(root, &root.join(answer))
}

fn resolve_tags(args: &InitArgs, asker: &mut Asker<'_>) -> Result<TagSetup, Error> {
    let raw = match &args.tags {
        Some(tags) => tags.clone(),
        None => asker
            .text("Tags of the backlog, comma separated (empty: any tag)", "")?
            .split(',')
            .map(str::to_owned)
            .collect(),
    };
    let raw: Vec<String> = raw
        .iter()
        .map(|tag| tag.trim().to_owned())
        .filter(|tag| !tag.is_empty())
        .collect();
    let tags = normalize_ordered(&raw).map_err(|problems| Error::ConfigInvalid {
        label: "the tags".to_owned(),
        problems,
    })?;
    let required = match args.tags_required {
        Some(required) => required,
        None => {
            let default = if tags.is_empty() { "0" } else { "1" };
            let answer = asker.text("Minimum tags per entry", default)?;
            answer
                .trim()
                .parse()
                .map_err(|_| Error::usage(format!("invalid tags_required {answer:?}")))?
        }
    };
    Ok(TagSetup { tags, required })
}

fn ask_toggle(
    asker: &mut Asker<'_>,
    given: Option<bool>,
    label: &str,
    recorded: Option<bool>,
) -> Result<bool, Error> {
    match given {
        Some(value) => Ok(value),
        None => asker.confirm(label, recorded.unwrap_or(true)),
    }
}

fn state_text(style: Style, plan: &FeaturePlan) -> String {
    match plan.outcome() {
        Outcome::Changed => style.bold("will change").to_string(),
        Outcome::AlreadyUpToDate => style.dim("already up to date").to_string(),
        Outcome::Skipped(SkipReason::Disabled) => style.dim("skipped (disabled)").to_string(),
        Outcome::Skipped(SkipReason::OtherBacklogModule) => style
            .warn("skipped (the justfile already declares another `mod backlog`)")
            .to_string(),
    }
}

fn print_plan(style: Style, root: &Utf8Path, plans: &[(Feature, FeaturePlan)], notes: &[String]) {
    anstream::println!("{} {}", style.bold("backlog init"), style.dim(root));
    anstream::println!();
    for (feature, plan) in plans {
        let detail = plan
            .detail
            .as_deref()
            .map(|detail| format!(" {}", style.dim(format!("({detail})"))))
            .unwrap_or_default();
        anstream::println!(
            "  {:<12} {}{detail}",
            feature.label(),
            state_text(style, plan)
        );
        for change in &plan.changes {
            anstream::println!("      {} {}", style.dim("-"), change.describe(root));
        }
    }
    for note in notes {
        anstream::println!();
        anstream::println!("{} {note}", style.mark(style::Mark::Warn));
    }
    anstream::println!();
}

fn print_applied(style: Style, report: &Report) {
    for (feature, outcome) in &report.features {
        let (mark, text) = match outcome {
            Outcome::Changed => (style::Mark::Done, "written"),
            Outcome::AlreadyUpToDate => (style::Mark::Unchanged, "already up to date"),
            Outcome::Skipped(_) => (style::Mark::Unchanged, "skipped"),
        };
        anstream::println!("{} {:<12} {text}", style.mark(mark), feature.label());
    }
}

pub async fn execute(
    cwd: &Utf8Path,
    args: &InitArgs,
    style: Style,
    prompter: &mut dyn Prompter,
) -> Result<Report, Error> {
    let cwd = cwd.canonicalize_utf8().map_err(io_error(cwd))?;
    let root = git::repo_root(&cwd).await?;
    let mut asker = Asker::new(args.yes, prompter);

    let dir = resolve_dir(args, &cwd, &root, &mut asker)?;
    let existing = if dir.join(CONFIG_FILE).exists() {
        Some(Config::load(&dir).await?)
    } else {
        None
    };
    let recorded = existing.as_ref().and_then(|config| config.install.clone());
    let mut notes = Vec::new();
    let tag_setup = match &existing {
        Some(_) => {
            if args.tags.is_some() || args.tags_required.is_some() {
                notes.push(
                    "--tags and --tags-required ignored: the config exists and keeps its tags"
                        .to_owned(),
                );
            }
            None
        }
        None => Some(resolve_tags(args, &mut asker)?),
    };
    let install = Install {
        git_hook: ask_toggle(
            &mut asker,
            explicit(args.git_hook, args.no_git_hook),
            "Install the git pre-commit hook",
            recorded.as_ref().map(|r| r.git_hook),
        )?,
        claude_hook: ask_toggle(
            &mut asker,
            explicit(args.claude_hook, args.no_claude_hook),
            "Install the Claude Code hooks",
            recorded.as_ref().map(|r| r.claude_hook),
        )?,
        skill: ask_toggle(
            &mut asker,
            explicit(args.skill, args.no_skill),
            "Install the Claude Code skill",
            recorded.as_ref().map(|r| r.skill),
        )?,
        justfile: ask_toggle(
            &mut asker,
            explicit(args.justfile, args.no_justfile),
            "Add the backlog module to the justfile",
            recorded.as_ref().map(|r| r.justfile),
        )?,
    };

    let backlog_rel = dir
        .strip_prefix(&root)
        .map(|rel| rel.as_str().replace('\\', "/"))
        .unwrap_or_default();
    let disabled = || FeaturePlan::skipped(SkipReason::Disabled);
    let plans = vec![
        (
            Feature::Config,
            record::plan(&dir, &install, Version::current(), tag_setup.as_ref())?,
        ),
        (
            Feature::GitHook,
            if install.git_hook {
                plan_git_hook(&root, &backlog_rel, false).await?
            } else {
                disabled()
            },
        ),
        (
            Feature::ClaudeHook,
            if install.claude_hook {
                plan_claude_hooks(&root.join(claude::SETTINGS_REL), false)?
            } else {
                disabled()
            },
        ),
        (
            Feature::Skill,
            if install.skill {
                plan_skill(
                    &root,
                    SkillPolicy {
                        replace_legacy_symlink: false,
                        force: args.force_skill,
                    },
                )?
            } else {
                disabled()
            },
        ),
        (
            Feature::Justfile,
            if install.justfile {
                plan_justfile_mod(&root, &backlog_rel, false)?
            } else {
                disabled()
            },
        ),
    ];

    print_plan(style, &root, &plans, &notes);
    let outcomes = |plans: &[(Feature, FeaturePlan)]| -> Vec<(Feature, Outcome)> {
        plans
            .iter()
            .map(|(feature, plan)| (*feature, plan.outcome()))
            .collect()
    };
    let nothing_to_do = plans.iter().all(|(_, plan)| plan.changes.is_empty());
    if nothing_to_do {
        anstream::println!(
            "{} everything is already up to date",
            style.mark(style::Mark::Unchanged)
        );
        return Ok(Report {
            features: outcomes(&plans),
            applied: false,
        });
    }
    if args.dry_run {
        anstream::println!(
            "{} dry run: nothing was changed",
            style.mark(style::Mark::Warn)
        );
        return Ok(Report {
            features: outcomes(&plans),
            applied: false,
        });
    }
    let approved = asker.confirm("Apply these changes?", true)?;
    if !approved {
        anstream::println!(
            "{} aborted: nothing was changed",
            style.mark(style::Mark::Warn)
        );
        return Ok(Report {
            features: outcomes(&plans),
            applied: false,
        });
    }

    let mut features = Vec::with_capacity(plans.len());
    for (feature, plan) in &plans {
        features.push((*feature, apply_plan(plan, LABEL_APPLY)?));
    }
    let report = Report {
        features,
        applied: true,
    };
    print_applied(style, &report);
    anstream::println!();
    anstream::println!("review the changes and commit them");
    Ok(report)
}

pub async fn run(args: InitArgs) -> Result<(), Error> {
    let cwd = std::env::current_dir()
        .map_err(|source| Error::Io {
            path: Utf8PathBuf::from("."),
            source,
        })
        .and_then(|path| {
            Utf8PathBuf::from_path_buf(path).map_err(|path| {
                Error::usage(format!(
                    "the current directory is not valid UTF-8: {}",
                    path.display()
                ))
            })
        })?;
    let mut prompter = LinePrompter::stdio();
    execute(&cwd, &args, Style::for_stdout(), &mut prompter)
        .await
        .map(drop)
}
