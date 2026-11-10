use std::process::ExitCode;
use std::sync::OnceLock;

use camino::{Utf8Path, Utf8PathBuf};
use clap::{Args, Parser, Subcommand};

use crate::check::{Finding, Level, check_backlog};
use crate::config::Config;
use crate::conflict::{self, Refusal};
use crate::deps::blocks;
use crate::dir::{self, ENV_PATH};
use crate::display::EntryLine;
use crate::edit::{Changes, adopt_entry, edit_entry};
use crate::entry::{Location, entry_ref};
use crate::error::Error;
use crate::hook::{HookEnv, hook_backlog_dir, pre_is_inert, run_post, run_pre};
use crate::ids;
use crate::lifecycle::{Outcome, Transition, reopen_entries, resolve_entries};
use crate::locate::locate_entry;
use crate::ops::{NewEntry, create_entry, remove_entries};
use crate::pathspec::PathBase;
use crate::query::{
    Needle, Query, Readiness, StatusScope, entry_json, parse_csv, parse_priorities, parse_sort,
    render_list, report_seal_failures, resolve_time, seal_failures,
};
use crate::refs::{RepairStatus, plan_gc_refs, reject_legacy_refs, repair_refs};
use crate::repin::{HEAD_OFF_REMOTE, RepinReport, repin_entries};
use crate::repo::Repo;
use crate::schema::Entry;
use crate::scope::{PathMatcher, Scope};
use crate::show::{DEFAULT_CONTEXT, expand_entry};
use crate::store::{entry_ids_on_disk, find_entry, read_all, read_entries};
use crate::tags::VocabularyChange;
use crate::theming::{ColorMode, Role, Themed};

#[derive(Parser)]
#[command(
    name = "backlog",
    version,
    about = "A project backlog stored as one sealed file per entry",
    styles = crate::theming::clap_styles()
)]
pub struct Cli {
    #[arg(short, long, global = true, action = clap::ArgAction::Count, help = "Log diagnostics to stderr (repeat for more; RUST_LOG overrides)")]
    pub verbose: u8,
    #[arg(
        long,
        global = true,
        value_enum,
        default_value_t,
        value_name = "WHEN",
        help = "When to colour output"
    )]
    pub color: ColorMode,
    #[command(subcommand)]
    pub command: Command,
}

static GLOBAL: OnceLock<Cli> = OnceLock::new();

impl Cli {
    pub fn install(self) -> &'static Self {
        GLOBAL.get_or_init(|| self)
    }

    pub fn global() -> Option<&'static Self> {
        GLOBAL.get()
    }
}

#[derive(Subcommand)]
pub enum Command {
    #[command(flatten)]
    Backlog(BacklogCommand),
    /// Set up this repository: config, hooks, skill
    Init(crate::init::InitArgs),
    /// Install or update the backlog binary itself
    #[command(name = "self")]
    SelfManage(crate::selfcmd::SelfArgs),
    /// Upgrade the config and every entry to the latest schema
    Migrate(crate::migrate::MigrateArgs),
    /// Hook entry points called by git and Claude Code
    #[command(subcommand, hide = true)]
    Hook(HookCommand),
}

#[derive(Subcommand)]
pub enum BacklogCommand {
    /// List entries
    List(ListArgs),
    /// Search entries by text
    Search(SearchArgs),
    /// Show an entry with the cited lines
    Show(ShowArgs),
    /// Translate the cited locations of entries from their pinned commit to HEAD
    Locate(LocateArgs),
    /// Add an entry
    Create(CreateArgs),
    /// Change an entry
    Edit(EditArgs),
    /// Mark entries resolved (they stay in the backlog, hidden from `list` by default)
    Resolve(ResolveArgs),
    /// Reopen resolved entries
    Reopen(IdsArgs),
    /// Remove entries (for mistakes; finished work is resolved)
    Rm(RmArgs),
    /// List the tag vocabulary
    Tags(TagsArgs),
    /// Validate the backlog
    Check(CheckArgs),
    /// Delete pin refs that nothing names any more
    GcRefs(DryArgs),
    /// Recreate missing pin refs
    RepairRefs(DryArgs),
    /// Re-pin entries whose pinned commit is not on any remote branch or not in this clone
    Repin(RepinArgs),
}

#[derive(Args)]
pub struct FilterArgs {
    /// Keep at most N entries
    #[arg(short = 'n', long)]
    pub limit: Option<i64>,
    /// Comma-separated sort fields: priority, added, id; a `-` prefix reverses
    #[arg(short = 's', long, allow_hyphen_values = true)]
    pub sort: Option<String>,
    #[arg(long)]
    pub priority: Option<String>,
    /// Comma-separated tags; keeps entries that carry any of them
    #[arg(long)]
    pub tag: Option<String>,
    /// Prefix of added_at_commit
    #[arg(long)]
    pub commit: Option<String>,
    /// A duration such as 7day, or a date; a bare date starts that local day
    #[arg(long)]
    pub since: Option<String>,
    /// A duration, or a date; a bare date includes that whole local day
    #[arg(long)]
    pub until: Option<String>,
    /// Substring of a location path; entries without locations never match
    #[arg(long)]
    pub path: Option<String>,
    /// Glob of repo-relative paths (comma-separated, repeatable); keeps entries with a location matching any
    #[arg(long, value_delimiter = ',')]
    pub glob: Vec<String>,
    /// Only resolved entries (the default is open entries only)
    #[arg(long, conflicts_with_all = ["all", "ready", "blocked"])]
    pub resolved: bool,
    /// Open and resolved entries
    #[arg(long, conflicts_with_all = ["resolved", "ready", "blocked"])]
    pub all: bool,
    /// Open entries without an open blocker
    #[arg(long, conflicts_with = "blocked")]
    pub ready: bool,
    /// Open entries with at least one open or missing blocker
    #[arg(long)]
    pub blocked: bool,
    /// Print JSON
    #[arg(short = 'r', long)]
    pub raw: bool,
}

#[derive(Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub filters: FilterArgs,
}

#[derive(Args)]
pub struct SearchArgs {
    /// Words to look for, joined with single spaces
    #[arg(required = true)]
    pub query: Vec<String>,
    /// Treat the query as a case-insensitive regular expression
    #[arg(long)]
    pub regex: bool,
    #[command(flatten)]
    pub filters: FilterArgs,
}

#[derive(Args)]
pub struct ShowArgs {
    pub id: String,
    #[arg(short = 'A', long)]
    pub after: Option<usize>,
    #[arg(short = 'B', long)]
    pub before: Option<usize>,
    #[arg(short = 'C', long)]
    pub context: Option<usize>,
    /// Also translate the locations to HEAD, as `locate` does
    #[arg(long)]
    pub now: bool,
    #[arg(short = 'r', long)]
    pub raw: bool,
}

#[derive(Args)]
pub struct LocateArgs {
    pub ids: Vec<String>,
    /// Print JSON
    #[arg(short = 'r', long)]
    pub raw: bool,
}

#[derive(Args)]
pub struct CreateArgs {
    pub note: String,
    /// path[:start[-end]], relative to the repository root
    pub locations: Vec<String>,
    /// Comma-separated tags; `backlog tags` lists the vocabulary
    #[arg(long)]
    pub tags: Option<String>,
    /// Do not add tags inferred from the locations
    #[arg(long)]
    pub no_infer: bool,
    #[arg(long)]
    pub priority: Option<i64>,
    #[arg(long)]
    pub blocked_by: Option<String>,
    /// Create the entry even when an open one has the same note and locations
    #[arg(long)]
    pub allow_duplicate: bool,
}

#[derive(Args)]
pub struct EditArgs {
    pub id: String,
    pub locations: Vec<String>,
    /// Comma-separated tags; replaces the whole set
    #[arg(long)]
    pub tags: Option<String>,
    #[arg(long)]
    pub priority: Option<i64>,
    #[arg(long, allow_hyphen_values = true)]
    pub note: Option<String>,
    #[arg(long)]
    pub blocked_by: Option<String>,
    /// Accept a file edited by hand (the user runs this, never an agent)
    #[arg(long)]
    pub adopt: bool,
}

#[derive(Args)]
pub struct TagsArgs {
    /// Show which tags' globs match these paths (path[:start[-end]]) instead of the vocabulary
    #[arg(long, num_args = 1.., value_name = "PATH")]
    pub of: Vec<String>,
    /// Print JSON
    #[arg(short = 'r', long)]
    pub raw: bool,
    #[command(subcommand)]
    pub action: Option<TagsAction>,
}

#[derive(Subcommand)]
pub enum TagsAction {
    /// Rename a tag in the vocabulary and on every entry that carries it
    Rename(RenameTagArgs),
}

#[derive(Args)]
pub struct RenameTagArgs {
    pub old: String,
    pub new: String,
}

#[derive(Args)]
pub struct ResolveArgs {
    pub ids: Vec<String>,
    /// What was done; stored sealed with the entry
    #[arg(long, allow_hyphen_values = true)]
    pub note: Option<String>,
}

#[derive(Args)]
pub struct IdsArgs {
    pub ids: Vec<String>,
}

#[derive(Args)]
pub struct RmArgs {
    pub ids: Vec<String>,
    /// Also delete an entry file that does not parse
    #[arg(long)]
    pub force: bool,
}

#[derive(Args)]
pub struct CheckArgs {
    /// Validate the version in the git index instead of the working tree
    #[arg(long)]
    pub staged: bool,
    #[arg(short = 'r', long)]
    pub raw: bool,
}

#[derive(Args)]
pub struct DryArgs {
    #[arg(long)]
    pub dry: bool,
}

#[derive(Args)]
pub struct RepinArgs {
    /// Entries to re-pin; by default every open entry whose pin is on no remote branch or missing
    pub ids: Vec<String>,
    #[arg(long)]
    pub dry: bool,
}

#[derive(Subcommand)]
pub enum HookCommand {
    /// Claude Code PreToolUse hook (payload on stdin)
    Pre,
    /// Claude Code PostToolUse hook (payload on stdin)
    Post,
    /// git pre-commit hook
    PreCommit { backlog_rel: String },
}

fn current_dir() -> Result<Utf8PathBuf, Error> {
    let cwd = std::env::current_dir().map_err(|source| Error::Io {
        path: Utf8PathBuf::from("."),
        source,
    })?;
    Utf8PathBuf::from_path_buf(cwd).map_err(|path| {
        Error::usage(format!(
            "the current directory is not UTF-8: {}",
            path.display()
        ))
    })
}

pub(crate) async fn no_backlog(cwd: Utf8PathBuf) -> Error {
    match crate::git::repo_root(&cwd).await {
        Ok(_) => Error::NoBacklog { cwd },
        Err(Error::NotARepository { .. }) => Error::NoBacklogOutsideGit { cwd },
        Err(_) => Error::NoBacklog { cwd },
    }
}

async fn locate_checked() -> Result<Utf8PathBuf, Error> {
    let cwd = current_dir()?;
    let found =
        dir::locate_with(&cwd, dir::configured_dir_from_env().as_deref()).map_err(|source| {
            Error::wrap(
                format!("cannot use the pointer file {}", source.path()),
                source,
            )
        })?;
    let Some(dir) = found else {
        return Err(no_backlog(cwd).await);
    };
    Config::enforce_min_version(&dir).await?;
    Ok(dir)
}

async fn open_repo(dir: &Utf8Path) -> Result<Repo, Error> {
    Repo::open(dir).await
}

async fn optional_root(dir: &Utf8Path) -> Result<Option<Utf8PathBuf>, Error> {
    match crate::git::repo_root(dir).await {
        Ok(root) => Ok(Some(root)),
        Err(Error::NotARepository { .. }) => Ok(None),
        Err(other) => Err(other),
    }
}

async fn path_base(dir: &Utf8Path) -> Result<PathBase, Error> {
    let root = optional_root(dir).await?;
    Ok(PathBase::new(root.as_deref(), &current_dir()?))
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(value).map_err(|source| Error::Json { source })?;
    println!("{text}");
    Ok(())
}

fn build_query(
    filters: &FilterArgs,
    search: Option<(&str, bool)>,
    base: &PathBase,
) -> Result<Query, Error> {
    let now = jiff::Timestamp::now();
    let limit = match filters.limit {
        None => None,
        Some(n) => Some(
            usize::try_from(n)
                .map_err(|_| Error::usage(format!("limit must not be negative, got {n}")))?,
        ),
    };
    let scope = match (filters.resolved, filters.all) {
        (true, _) => StatusScope::Resolved,
        (_, true) => StatusScope::All,
        (false, false) => StatusScope::Open,
    };
    let readiness = match (filters.ready, filters.blocked) {
        (true, _) => Some(Readiness::Ready),
        (_, true) => Some(Readiness::Blocked),
        (false, false) => None,
    };
    Ok(Query {
        scope,
        readiness,
        limit,
        sort: parse_sort(filters.sort.as_deref().unwrap_or_default())?,
        priority: filters
            .priority
            .as_deref()
            .map(parse_priorities)
            .transpose()?,
        tags: filters
            .tag
            .as_deref()
            .map(|text| parse_csv(text).iter().map(|t| t.to_lowercase()).collect()),
        commit: filters.commit.clone(),
        since: filters
            .since
            .as_deref()
            .map(|v| resolve_time(v, now, false))
            .transpose()?,
        until: filters
            .until
            .as_deref()
            .map(|v| resolve_time(v, now, true))
            .transpose()?,
        path: filters.path.as_deref().map(|path| base.query(path)),
        globs: (!filters.glob.is_empty())
            .then(|| {
                let patterns: Vec<String> = filters
                    .glob
                    .iter()
                    .flat_map(|glob| base.query(glob))
                    .collect();
                PathMatcher::new(&patterns)
            })
            .transpose()
            .map_err(|message| Error::usage(format!("invalid --glob pattern {message}")))?,
        search: search
            .map(|(query, regex)| Needle::new(query, regex))
            .transpose()?,
    })
}

async fn run_query(
    dir: &Utf8Path,
    filters: &FilterArgs,
    search: Option<(&str, bool)>,
) -> Result<ExitCode, Error> {
    let base = if filters.path.is_some() || !filters.glob.is_empty() {
        path_base(dir).await?
    } else {
        PathBase::default()
    };
    let query = build_query(filters, search, &base)?;
    let read = read_entries(dir).await?;
    let mut conflicted = read.conflicted;
    match Repo::open(dir).await {
        Ok(repo) => {
            for found in conflict::unmerged(&repo).await? {
                if !conflicted.contains(&found.id) {
                    conflicted.push(found.id);
                }
            }
        }
        Err(Error::NotARepository { .. }) => {}
        Err(other) => return Err(other),
    }
    conflict::report_skipped(&conflicted);
    let usable: Vec<Entry> = read
        .usable
        .into_iter()
        .filter(|entry| !conflicted.iter().any(|id| id == entry.id.as_str()))
        .collect();
    let found = query.run(usable);
    if filters.raw {
        let rows = found
            .iter()
            .map(entry_json)
            .collect::<Result<Vec<_>, Error>>()?;
        print_json(&rows)?;
    } else if !found.is_empty() {
        println!("{}", render_list(&found));
    }
    report_seal_failures(seal_failures(&found));
    Ok(ExitCode::SUCCESS)
}

async fn run_show(dir: &Utf8Path, args: &ShowArgs) -> Result<ExitCode, Error> {
    let repo = open_repo(dir).await?;
    let id = ids::resolve(&repo.dir, &args.id)?;
    let entry = find_entry(&repo.dir, &id).await?;
    let before = args.before.or(args.context).unwrap_or(DEFAULT_CONTEXT);
    let after = args.after.or(args.context).unwrap_or(DEFAULT_CONTEXT);
    let dependents = blocks(&read_all(&repo.dir).await?, &entry.id);
    let now = if args.now {
        match locate_entry(&repo, &entry).await {
            Ok(translation) => Some(translation),
            Err(error) => {
                crate::report::print(&error);
                None
            }
        }
    } else {
        None
    };
    let expanded = expand_entry(&repo, entry, dependents, before, after).await?;
    if args.raw {
        let mut json = expanded.to_json()?;
        if let (Some(now), Some(object)) = (&now, json.as_object_mut()) {
            object.insert(
                "now".to_owned(),
                serde_json::to_value(&now.locations).map_err(|source| Error::Json { source })?,
            );
        }
        print_json(&json)?;
    } else {
        println!("{}", expanded.render());
        if let Some(now) = &now {
            println!(
                "\n{} (HEAD {}):",
                "now".role(Role::Heading),
                now.head[..now.head.len().min(8)].role(Role::Sha)
            );
            for line in now.render_lines() {
                println!("  {line}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_locate(dir: &Utf8Path, args: &LocateArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    let repo = open_repo(dir).await?;
    let mut found = Vec::with_capacity(args.ids.len());
    let mut failed = false;
    for input in &args.ids {
        let result = match ids::resolve(&repo.dir, input) {
            Ok(id) => match find_entry(&repo.dir, &id).await {
                Ok(entry) => locate_entry(&repo, &entry).await,
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        match result {
            Ok(translation) => {
                failed |= translation.has_errors();
                found.push(translation);
            }
            Err(error) => {
                failed = true;
                crate::report::print(&error);
            }
        }
    }
    if args.raw {
        print_json(&found)?;
    } else {
        for translation in &found {
            for line in translation.render_lines() {
                println!("{}  {line}", (&translation.id).role(Role::Id));
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn run_create(dir: &Utf8Path, args: &CreateArgs) -> Result<ExitCode, Error> {
    let priority = args
        .priority
        .ok_or_else(|| Error::usage("--priority is required"))?;
    if args.locations.is_empty() {
        return Err(Error::usage_with_help(
            "at least one location is required",
            "path[:start[-end]]",
        ));
    }
    let blocked: Vec<String> = args
        .blocked_by
        .as_deref()
        .map(parse_csv)
        .unwrap_or_default();
    let tags: Vec<String> = args.tags.as_deref().map(parse_csv).unwrap_or_default();
    let repo = open_repo(dir).await?;
    let cwd = current_dir()?;
    let created = create_entry(
        &repo,
        &NewEntry {
            infer: !args.no_infer,
            tags: &tags,
            priority,
            blocked_by: &blocked,
            note: &args.note,
            locations: &args.locations,
            cwd: &cwd,
            allow_duplicate: args.allow_duplicate,
        },
    )
    .await?;
    for location in &created.rewritten {
        eprintln!("location: {}", location.display());
    }
    for note in &created.notes {
        eprintln!("{note}");
    }
    for warning in &created.warnings {
        eprintln!("{} {warning}", "warning:".role(Role::Warning).on_stderr());
    }
    if !created.inferred.is_empty() {
        eprintln!(
            "{} {} (inferred: {})",
            "tags:".role(Role::Muted).on_stderr(),
            created.tags.join(", ").role(Role::Tag).on_stderr(),
            created.inferred.join(", ").role(Role::Tag).on_stderr()
        );
    }
    eprintln!(
        "{} {}",
        "recorded".role(Role::Success).on_stderr(),
        created.line.on_stderr()
    );
    println!("{}", created.id.role(Role::Id));
    Ok(ExitCode::SUCCESS)
}

async fn run_rm(dir: &Utf8Path, args: &RmArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    let repo = open_repo(dir).await?;
    for removed in remove_entries(&repo, &args.ids, args.force).await? {
        let verb = "removed".role(Role::Success);
        match &removed.line {
            Some(line) => println!("{verb} {line}"),
            None if removed.unparseable => {
                println!("{verb} {} (unparseable)", (&removed.id).role(Role::Id));
            }
            None => println!("{verb} {}", (&removed.id).role(Role::Id)),
        }
        if let Some(path) = &removed.staged {
            println!("staged the deletion of {}", path.role(Role::Path));
        }
        if !removed.dependents.is_empty() {
            eprintln!(
                "{} {} still lists {} in blocked_by; `backlog check` will report the dangling blocker until they are edited",
                "warning:".role(Role::Warning).on_stderr(),
                removed.dependents.join(", ").role(Role::Id).on_stderr(),
                (&removed.id).role(Role::Id).on_stderr()
            );
        }
        if !removed.kept.is_empty() {
            println!(
                "  its pin refs are kept because another branch or worktree still names them: {}",
                removed.kept.join(", ")
            );
            println!(
                "  commit the deletion; `backlog check` only warns about it, and `backlog gc-refs` drops the refs once nothing names them"
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn report_outcomes(outcomes: &[Outcome], done: &str, already: &str) -> ExitCode {
    let mut failed = false;
    for outcome in outcomes {
        match &outcome.result {
            Ok(applied) if applied.transition == Transition::Applied => {
                println!("{} {}", done.role(Role::Success), applied.line);
            }
            Ok(_) => println!(
                "{} is {}",
                (&outcome.id).role(Role::Id),
                format!("already {already}").role(Role::Muted)
            ),
            Err(error) => {
                failed = true;
                crate::report::print(error);
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

async fn run_resolve(dir: &Utf8Path, args: &ResolveArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    if args.note.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return Err(Error::usage("--note must not be empty"));
    }
    let repo = open_repo(dir).await?;
    reject_legacy_refs(&repo).await?;
    let outcomes = resolve_entries(&repo, &args.ids, args.note.as_deref()).await;
    Ok(report_outcomes(&outcomes, "resolved", "resolved"))
}

async fn run_reopen(dir: &Utf8Path, args: &IdsArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    let repo = open_repo(dir).await?;
    reject_legacy_refs(&repo).await?;
    let outcomes = reopen_entries(&repo, &args.ids).await;
    Ok(report_outcomes(&outcomes, "reopened", "open"))
}

async fn run_tag_rename(dir: &Utf8Path, args: &RenameTagArgs) -> Result<ExitCode, Error> {
    let repo = open_repo(dir).await?;
    let renamed = crate::tags::rename_tag(&repo, &args.old, &args.new).await?;
    match renamed.vocabulary {
        VocabularyChange::Renamed => println!(
            "{} {} to {} in the vocabulary",
            "renamed".role(Role::Success),
            (&renamed.old).role(Role::Tag),
            (&renamed.new).role(Role::Tag)
        ),
        VocabularyChange::Added => println!(
            "{} {} to the vocabulary",
            "added".role(Role::Success),
            (&renamed.new).role(Role::Tag)
        ),
        VocabularyChange::Unchanged => {}
    }
    let mut failed = false;
    for outcome in &renamed.outcomes {
        match &outcome.result {
            Ok(retagged) if retagged.transition == Transition::Applied => {
                println!("{} {}", "retagged".role(Role::Success), retagged.line);
            }
            Ok(_) => println!(
                "{} {}",
                (&outcome.id).role(Role::Id),
                "does not carry the tag".role(Role::Muted)
            ),
            Err(error) => {
                failed = true;
                crate::report::print(error);
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn run_tags(dir: &Utf8Path, args: &TagsArgs) -> Result<ExitCode, Error> {
    if let Some(TagsAction::Rename(rename)) = &args.action {
        return run_tag_rename(dir, rename).await;
    }
    let config = Config::load(dir).await?;
    if !args.of.is_empty() {
        let root = optional_root(dir).await?;
        let base = PathBase::new(root.as_deref(), &current_dir()?);
        let locations = match root {
            Some(root) => match base.resolve(&crate::git::Git::new(root), &args.of).await? {
                Ok(resolved) => resolved.locations,
                Err(problems) => {
                    for problem in problems {
                        crate::report::print(&Error::usage(problem));
                    }
                    return Ok(ExitCode::FAILURE);
                }
            },
            None => args
                .of
                .iter()
                .map(|spec| {
                    let parsed = Location::parse(spec);
                    let path = base
                        .query(&parsed.path)
                        .into_iter()
                        .next()
                        .unwrap_or_default();
                    Location { path, ..parsed }
                })
                .collect(),
        };
        let scope = Scope::new(&config);
        if args.raw {
            print_json(&crate::tags::of_json(&scope, &locations))?;
        } else {
            println!("{}", crate::tags::render_of(&scope, &locations));
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.raw {
        print_json(&crate::tags::to_json(&config))?;
    } else {
        println!("{}", crate::tags::render(&config));
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_edit(dir: &Utf8Path, args: &EditArgs) -> Result<ExitCode, Error> {
    let repo = open_repo(dir).await?;
    let given = args.tags.is_some()
        || args.priority.is_some()
        || args.note.is_some()
        || args.blocked_by.is_some();
    if args.adopt {
        if given || !args.locations.is_empty() {
            return Err(Error::usage(
                "--adopt cannot be combined with other options or locations",
            ));
        }
        let adopted = adopt_entry(&repo, &args.id).await?;
        for warning in &adopted.warnings {
            eprintln!("{} {warning}", "warning:".role(Role::Warning).on_stderr());
        }
        println!(
            "{} {}",
            "adopted".role(Role::Success),
            (&adopted.entry.id).role(Role::Id)
        );
        return Ok(ExitCode::SUCCESS);
    }
    let changes = Changes {
        tags: args.tags.as_deref().map(parse_csv),
        priority: args.priority,
        note: args.note.clone(),
        blocked_by: args.blocked_by.as_deref().map(parse_csv),
        locations: (!args.locations.is_empty()).then(|| args.locations.clone()),
        cwd: current_dir()?,
    };
    let edited = edit_entry(&repo, &args.id, &changes).await?;
    for location in &edited.rewritten {
        eprintln!("location: {}", location.display());
    }
    for note in &edited.notes {
        eprintln!("{note}");
    }
    for warning in &edited.warnings {
        eprintln!("{} {warning}", "warning:".role(Role::Warning).on_stderr());
    }
    println!(
        "{} {}",
        "edited".role(Role::Success),
        EntryLine::new(&edited.entry.id, edited.entry.priority, &edited.entry.note)
    );
    Ok(ExitCode::SUCCESS)
}

fn print_findings(findings: &[Finding]) {
    for finding in findings {
        let level = match finding.level {
            Level::Error => "error",
            Level::Warning => "warning",
        };
        println!("{level}: {}: {}", finding.place, finding.message);
    }
    print_summary(findings);
}

fn print_styled_findings(findings: &[Finding]) {
    for finding in findings {
        let level = match finding.level {
            Level::Error => "error".role(Role::Error),
            Level::Warning => "warning".role(Role::Warning),
        };
        println!(
            "{level}: {}: {}",
            (&finding.place).role(Role::Path),
            finding.message
        );
    }
    print_summary(findings);
}

fn print_summary(findings: &[Finding]) {
    let (errors, warnings) = counts(findings);
    println!("{errors} errors, {warnings} warnings");
}

fn counts(findings: &[Finding]) -> (usize, usize) {
    let errors = findings.iter().filter(|f| f.level == Level::Error).count();
    (errors, findings.len() - errors)
}

async fn run_check(dir: &Utf8Path, args: &CheckArgs) -> Result<ExitCode, Error> {
    let findings = check_backlog(dir, args.staged).await;
    if args.raw {
        print_json(&findings)?;
    } else {
        print_styled_findings(&findings);
    }
    Ok(if counts(&findings).0 > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn run_gc_refs(dir: &Utf8Path, args: &DryArgs) -> Result<ExitCode, Error> {
    let repo = open_repo(dir).await?;
    let plan = plan_gc_refs(&repo).await?;
    let verb = if args.dry {
        "would delete".role(Role::Muted)
    } else {
        "deleted".role(Role::Success)
    };
    for orphan in &plan.orphans {
        let name = entry_ref(&orphan.id, &orphan.commit);
        if !args.dry {
            repo.git.delete_ref(&name).await?;
        }
        println!("{verb} {name}");
    }
    println!("{verb} {} pin ref(s)", plan.orphans.len());
    if plan.kept_elsewhere > 0 {
        println!(
            "kept {} pin ref(s) whose entry exists only in another branch, worktree or stash",
            plan.kept_elsewhere
        );
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_repair_refs(dir: &Utf8Path, args: &DryArgs) -> Result<ExitCode, Error> {
    let repo = open_repo(dir).await?;
    let results = repair_refs(&repo, args.dry).await?;
    let (created_verb, repointed_verb) = if args.dry {
        (
            "would create".role(Role::Muted),
            "would repoint".role(Role::Muted),
        )
    } else {
        (
            "created".role(Role::Success),
            "repointed".role(Role::Success),
        )
    };
    for r in &results {
        match r.status {
            RepairStatus::Created => println!("{created_verb} {}", entry_ref(&r.id, &r.commit)),
            RepairStatus::Repointed => println!("{repointed_verb} {}", entry_ref(&r.id, &r.commit)),
            RepairStatus::Unrepairable => println!(
                "{} {} names commit {}, which is not in this clone",
                "unrepairable:".role(Role::Error),
                (&r.id).role(Role::Id),
                (&r.commit).role(Role::Sha)
            ),
            RepairStatus::Fine => {}
        }
    }
    let count = |status| results.iter().filter(|r| r.status == status).count();
    let unrepairable = count(RepairStatus::Unrepairable);
    println!(
        "{created_verb} {}, {repointed_verb} {}, already fine {}, unrepairable {unrepairable}",
        count(RepairStatus::Created),
        count(RepairStatus::Repointed),
        count(RepairStatus::Fine),
    );
    if unrepairable > 0 {
        println!(
            "{unrepairable} unrepairable: the commits are not in this clone; fix each with backlog edit <id> <locations> (backlog repin prints the command)"
        );
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_repin(dir: &Utf8Path, args: &RepinArgs) -> Result<ExitCode, Error> {
    let repo = open_repo(dir).await?;
    let reports = repin_entries(&repo, &args.ids, args.dry).await?;
    if reports.is_empty() {
        println!("{}", "nothing to repin".role(Role::Muted));
        return Ok(ExitCode::SUCCESS);
    }
    if reports.iter().all(RepinReport::is_not_yet) {
        println!(
            "{}",
            format!("nothing to repin yet: {HEAD_OFF_REMOTE}").role(Role::Muted)
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut failed = false;
    for report in &reports {
        failed |= report.needs_attention();
        match &report.result {
            Ok(_) => {
                if let Some(line) = report.render(args.dry) {
                    println!("{line}");
                }
            }
            Err(error) => {
                eprintln!("{}:", (&report.id).role(Role::Id).on_stderr());
                crate::report::print(error);
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn read_stdin() -> Result<String, Error> {
    use tokio::io::AsyncReadExt as _;
    let mut text = String::new();
    tokio::io::stdin()
        .read_to_string(&mut text)
        .await
        .map_err(|source| Error::Io {
            path: Utf8PathBuf::from("<stdin>"),
            source,
        })?;
    Ok(text)
}

fn hook_failure(error: &crate::hook::HookError) -> ExitCode {
    eprintln!("backlog hook failed: {error}");
    ExitCode::FAILURE
}

async fn warn_if_too_old(dir: &Utf8Path, skipped: &str) -> bool {
    match Config::enforce_min_version(dir).await {
        Err(Error::TooOld { required, current }) => {
            eprintln!(
                "backlog: this repository requires backlog {required} or later (found {current}); {skipped} is skipped. Run `backlog self update`."
            );
            true
        }
        Ok(()) | Err(_) => false,
    }
}

async fn run_hook_pre() -> Result<ExitCode, Error> {
    let input = read_stdin().await?;
    let env = HookEnv::from_process();
    if let Ok(env) = &env
        && let Ok(payload) = serde_json::from_str(&input)
        && !pre_is_inert(&payload)
        && let Some(dir) = hook_backlog_dir(&payload, env)
    {
        warn_if_too_old(&dir, "the backlog hook").await;
    }
    let outcome = env.and_then(|env| run_pre(&input, &env));
    match outcome {
        Ok(Some(line)) => {
            println!("{line}");
            Ok(ExitCode::SUCCESS)
        }
        Ok(None) => Ok(ExitCode::SUCCESS),
        Err(error) => Ok(hook_failure(&error)),
    }
}

async fn run_hook_post() -> Result<ExitCode, Error> {
    let input = read_stdin().await?;
    let handle = tokio::runtime::Handle::current();
    let outcome = tokio::task::spawn_blocking(move || {
        let env = HookEnv::from_process()?;
        run_post(&input, &env, |dir| {
            if handle.block_on(warn_if_too_old(dir, "the backlog check")) {
                return Ok(Vec::new());
            }
            let findings = handle.block_on(check_backlog(dir, false));
            Ok(findings
                .into_iter()
                .filter(|f| f.level == Level::Error)
                .collect())
        })
    })
    .await
    .map_err(|e| Error::usage(format!("hook task failed: {e}")))?;
    match outcome {
        Ok(Some(line)) => {
            println!("{line}");
            Ok(ExitCode::SUCCESS)
        }
        Ok(None) => Ok(ExitCode::SUCCESS),
        Err(error) => Ok(hook_failure(&error)),
    }
}

async fn run_hook_pre_commit(backlog_rel: &str) -> Result<ExitCode, Error> {
    let cwd = current_dir()?;
    let top = crate::git::repo_root(&cwd).await?;
    let git = crate::git::Git::new(top.clone());
    let touched = git
        .out(&["diff", "--cached", "--name-only", "--", backlog_rel])
        .await?;
    if touched.trim().is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let dir = top.join(backlog_rel);
    if warn_if_too_old(&dir, "the backlog check").await {
        return Ok(ExitCode::SUCCESS);
    }
    let findings = check_backlog(&dir, true).await;
    print_findings(&findings);
    if counts(&findings).0 == 0 {
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("backlog: the staged backlog changes failed the check; the commit was aborted");
    eprintln!(
        "  recover: a wrongly staged deletion or a hand-edited or broken entry file is undone with `git restore --staged --worktree <file>`, then redone through `backlog create|edit|resolve|reopen|rm`"
    );
    eprintln!(
        "  to unstage every backlog change and keep the files as they are: git restore --staged {backlog_rel}"
    );
    eprintln!(
        "  `backlog check --staged` repeats the check without committing; never recompute a seal, and run `backlog edit <id> --adopt` only when the user asks"
    );
    Ok(ExitCode::FAILURE)
}

async fn refuse_conflicts(command: &BacklogCommand, dir: &Utf8Path) -> Result<(), Error> {
    let (inputs, refusal) = match command {
        BacklogCommand::Show(args) => (std::slice::from_ref(&args.id), Refusal::Any),
        BacklogCommand::Edit(args) => (std::slice::from_ref(&args.id), Refusal::Any),
        BacklogCommand::Resolve(args) => (args.ids.as_slice(), Refusal::Any),
        BacklogCommand::Reopen(args) => (args.ids.as_slice(), Refusal::Any),
        BacklogCommand::Rm(args) => (args.ids.as_slice(), Refusal::ContentOnly),
        BacklogCommand::Repin(args) => (args.ids.as_slice(), Refusal::Any),
        BacklogCommand::List(_)
        | BacklogCommand::Search(_)
        | BacklogCommand::Locate(_)
        | BacklogCommand::Create(_)
        | BacklogCommand::Tags(_)
        | BacklogCommand::Check(_)
        | BacklogCommand::GcRefs(_)
        | BacklogCommand::RepairRefs(_) => return Ok(()),
    };
    let known = entry_ids_on_disk(dir);
    let wanted: Vec<String> = inputs
        .iter()
        .filter_map(|input| ids::resolve_in(&known, input).ok())
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let repo = open_repo(dir).await?;
    conflict::refuse(&repo, &wanted, refusal).await
}

async fn dispatch_backlog(command: &BacklogCommand, dir: &Utf8Path) -> Result<ExitCode, Error> {
    refuse_conflicts(command, dir).await?;
    match command {
        BacklogCommand::List(args) => run_query(dir, &args.filters, None).await,
        BacklogCommand::Search(args) => {
            let query = args.query.join(" ");
            run_query(dir, &args.filters, Some((&query, args.regex))).await
        }
        BacklogCommand::Show(args) => run_show(dir, args).await,
        BacklogCommand::Locate(args) => run_locate(dir, args).await,
        BacklogCommand::Create(args) => run_create(dir, args).await,
        BacklogCommand::Edit(args) => run_edit(dir, args).await,
        BacklogCommand::Resolve(args) => run_resolve(dir, args).await,
        BacklogCommand::Reopen(args) => run_reopen(dir, args).await,
        BacklogCommand::Rm(args) => run_rm(dir, args).await,
        BacklogCommand::Tags(args) => run_tags(dir, args).await,
        BacklogCommand::Check(args) => run_check(dir, args).await,
        BacklogCommand::GcRefs(args) => run_gc_refs(dir, args).await,
        BacklogCommand::RepairRefs(args) => run_repair_refs(dir, args).await,
        BacklogCommand::Repin(args) => run_repin(dir, args).await,
    }
}

pub async fn dispatch(command: &Command) -> Result<ExitCode, Error> {
    match command {
        Command::Backlog(command) => {
            let dir = locate_checked().await?;
            dispatch_backlog(command, &dir).await
        }
        Command::Init(args) => crate::init::run(args.clone())
            .await
            .map(|()| ExitCode::SUCCESS),
        Command::SelfManage(args) => crate::selfcmd::run(args.clone())
            .await
            .map(|()| ExitCode::SUCCESS),
        Command::Migrate(args) => crate::migrate::run(args).await,
        Command::Hook(HookCommand::Pre) => run_hook_pre().await,
        Command::Hook(HookCommand::Post) => run_hook_post().await,
        Command::Hook(HookCommand::PreCommit { backlog_rel }) => {
            run_hook_pre_commit(backlog_rel).await
        }
    }
}

pub const fn env_path_name() -> &'static str {
    ENV_PATH
}
