use std::process::ExitCode;

use camino::Utf8PathBuf;
use clap::{Args, Parser, Subcommand};

use crate::check::{Finding, Level, check_backlog};
use crate::config::Config;
use crate::deps::blocks;
use crate::dir::{ENV_PATH, locate_backlog_dir};
use crate::edit::{Changes, adopt_entry, edit_entry};
use crate::entry::{Location, entry_ref};
use crate::error::Error;
use crate::hook::{HookEnv, run_post, run_pre};
use crate::lifecycle::{Outcome, Transition, reopen_entries, resolve_entries};
use crate::locate::locate_entry;
use crate::ops::{NewEntry, create_entry, remove_entries};
use crate::query::{
    Needle, Query, Readiness, StatusScope, parse_csv, parse_priorities, parse_sort, render_list,
    resolve_time,
};
use crate::refs::{RepairStatus, orphan_pin_refs, reject_legacy_refs, repair_refs};
use crate::repo::Repo;
use crate::scope::{PathMatcher, Scope};
use crate::show::{DEFAULT_CONTEXT, expand_entry};
use crate::store::{find_entry, read_all};

#[derive(Parser)]
#[command(
    name = "backlog",
    version,
    about = "A project backlog stored as one sealed file per entry"
)]
pub struct Cli {
    #[arg(short, long, global = true, action = clap::ArgAction::Count, help = "Log diagnostics to stderr (repeat for more; RUST_LOG overrides)")]
    pub verbose: u8,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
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
    pub query: String,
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

fn backlog_dir() -> Result<Utf8PathBuf, Error> {
    Ok(locate_backlog_dir(&current_dir()?))
}

async fn open_repo() -> Result<Repo, Error> {
    Repo::open(&backlog_dir()?).await
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(value).map_err(|source| Error::Json { source })?;
    println!("{text}");
    Ok(())
}

fn build_query(filters: &FilterArgs, search: Option<(&str, bool)>) -> Result<Query, Error> {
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
        path: filters.path.clone(),
        globs: (!filters.glob.is_empty())
            .then(|| PathMatcher::new(&filters.glob))
            .transpose()
            .map_err(|message| Error::usage(format!("invalid --glob pattern {message}")))?,
        search: search
            .map(|(query, regex)| Needle::new(query, regex))
            .transpose()?,
    })
}

async fn run_query(filters: &FilterArgs, search: Option<(&str, bool)>) -> Result<ExitCode, Error> {
    let query = build_query(filters, search)?;
    let entries = read_all(&backlog_dir()?).await;
    let found = query.run(entries);
    if filters.raw {
        print_json(&found)?;
    } else if !found.is_empty() {
        println!("{}", render_list(&found));
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_show(args: &ShowArgs) -> Result<ExitCode, Error> {
    let repo = open_repo().await?;
    let entry = find_entry(&repo.dir, &args.id).await?;
    let before = args.before.or(args.context).unwrap_or(DEFAULT_CONTEXT);
    let after = args.after.or(args.context).unwrap_or(DEFAULT_CONTEXT);
    let dependents = blocks(&read_all(&repo.dir).await, &entry.id);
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
            println!("\nnow (HEAD {}):", &now.head[..now.head.len().min(8)]);
            for line in now.render_lines() {
                println!("  {line}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_locate(args: &LocateArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    let repo = open_repo().await?;
    let mut found = Vec::with_capacity(args.ids.len());
    let mut failed = false;
    for id in &args.ids {
        let result = match find_entry(&repo.dir, id).await {
            Ok(entry) => locate_entry(&repo, &entry).await,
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
                println!("{}  {line}", translation.id);
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn run_create(args: &CreateArgs) -> Result<ExitCode, Error> {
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
    let repo = open_repo().await?;
    let created = create_entry(
        &repo,
        &NewEntry {
            infer: !args.no_infer,
            tags: &tags,
            priority,
            blocked_by: &blocked,
            note: &args.note,
            locations: &args.locations,
        },
    )
    .await?;
    for warning in &created.warnings {
        eprintln!("warning: {warning}");
    }
    if !created.inferred.is_empty() {
        eprintln!(
            "tags: {} (inferred: {})",
            created.tags.join(", "),
            created.inferred.join(", ")
        );
    }
    println!("{}", created.id);
    Ok(ExitCode::SUCCESS)
}

async fn run_rm(args: &RmArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    let repo = open_repo().await?;
    for removed in remove_entries(&repo, &args.ids).await? {
        println!("removed {}", removed.id);
        if !removed.dependents.is_empty() {
            eprintln!(
                "warning: {} still lists {} in blocked_by; `backlog check` will report the dangling blocker until they are edited",
                removed.dependents.join(", "),
                removed.id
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
            Ok(Transition::Applied) => println!("{done} {}", outcome.id),
            Ok(Transition::Unchanged) => println!("{} is already {already}", outcome.id),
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

async fn run_resolve(args: &ResolveArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    if args.note.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return Err(Error::usage("--note must not be empty"));
    }
    let repo = open_repo().await?;
    reject_legacy_refs(&repo).await?;
    let outcomes = resolve_entries(&repo, &args.ids, args.note.as_deref()).await;
    Ok(report_outcomes(&outcomes, "resolved", "resolved"))
}

async fn run_reopen(args: &IdsArgs) -> Result<ExitCode, Error> {
    if args.ids.is_empty() {
        return Err(Error::usage("at least one id is required"));
    }
    let repo = open_repo().await?;
    reject_legacy_refs(&repo).await?;
    let outcomes = reopen_entries(&repo, &args.ids).await;
    Ok(report_outcomes(&outcomes, "reopened", "open"))
}

async fn run_tags(args: &TagsArgs) -> Result<ExitCode, Error> {
    let config = Config::load(&backlog_dir()?).await?;
    if !args.of.is_empty() {
        let locations: Vec<Location> = args.of.iter().map(|spec| Location::parse(spec)).collect();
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

async fn run_edit(args: &EditArgs) -> Result<ExitCode, Error> {
    let repo = open_repo().await?;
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
            eprintln!("warning: {warning}");
        }
        println!("adopted {}", args.id);
        return Ok(ExitCode::SUCCESS);
    }
    let changes = Changes {
        tags: args.tags.as_deref().map(parse_csv),
        priority: args.priority,
        note: args.note.clone(),
        blocked_by: args.blocked_by.as_deref().map(parse_csv),
        locations: (!args.locations.is_empty()).then(|| args.locations.clone()),
    };
    let edited = edit_entry(&repo, &args.id, &changes).await?;
    for warning in &edited.warnings {
        eprintln!("warning: {warning}");
    }
    println!("edited {}", args.id);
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
    let (errors, warnings) = counts(findings);
    println!("{errors} errors, {warnings} warnings");
}

fn counts(findings: &[Finding]) -> (usize, usize) {
    let errors = findings.iter().filter(|f| f.level == Level::Error).count();
    (errors, findings.len() - errors)
}

async fn run_check(args: &CheckArgs) -> Result<ExitCode, Error> {
    let findings = check_backlog(&backlog_dir()?, args.staged).await;
    if args.raw {
        print_json(&findings)?;
    } else {
        print_findings(&findings);
    }
    Ok(if counts(&findings).0 > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn run_gc_refs(args: &DryArgs) -> Result<ExitCode, Error> {
    let repo = open_repo().await?;
    let orphans = orphan_pin_refs(&repo).await?;
    let verb = if args.dry { "would delete" } else { "deleted" };
    for orphan in &orphans {
        let name = entry_ref(&orphan.id, &orphan.commit);
        if !args.dry {
            repo.git.delete_ref(&name).await?;
        }
        println!("{verb} {name}");
    }
    println!("{verb} {} pin ref(s)", orphans.len());
    Ok(ExitCode::SUCCESS)
}

async fn run_repair_refs(args: &DryArgs) -> Result<ExitCode, Error> {
    let repo = open_repo().await?;
    let results = repair_refs(&repo, args.dry).await?;
    let verb = if args.dry { "would create" } else { "created" };
    for r in results.iter().filter(|r| r.status == RepairStatus::Created) {
        println!("{verb} {}", entry_ref(&r.id, &r.commit));
    }
    for r in results
        .iter()
        .filter(|r| r.status == RepairStatus::Unrepairable)
    {
        println!(
            "unrepairable: {} names commit {}, which is not in this clone",
            r.id, r.commit
        );
    }
    let count = |status| results.iter().filter(|r| r.status == status).count();
    println!(
        "{verb} {}, already fine {}, unrepairable {}",
        count(RepairStatus::Created),
        count(RepairStatus::Fine),
        count(RepairStatus::Unrepairable)
    );
    Ok(ExitCode::SUCCESS)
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

async fn run_hook_pre() -> Result<ExitCode, Error> {
    let input = read_stdin().await?;
    let outcome = HookEnv::from_process().and_then(|env| run_pre(&input, &env));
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
            let findings = handle.block_on(check_backlog(dir, false));
            Ok(findings
                .into_iter()
                .filter(|f| f.level == Level::Error)
                .map(|f| format!("- {}: {}", f.place, f.message))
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
    if let Err(Error::TooOld { required, current }) = Config::load(&dir).await {
        eprintln!(
            "backlog: this repository requires backlog {required} or later (found {current}); skipping the backlog check. Run `backlog self update`."
        );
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

pub async fn dispatch(command: &Command) -> Result<ExitCode, Error> {
    match command {
        Command::List(args) => run_query(&args.filters, None).await,
        Command::Search(args) => run_query(&args.filters, Some((&args.query, args.regex))).await,
        Command::Show(args) => run_show(args).await,
        Command::Locate(args) => run_locate(args).await,
        Command::Create(args) => run_create(args).await,
        Command::Edit(args) => run_edit(args).await,
        Command::Resolve(args) => run_resolve(args).await,
        Command::Reopen(args) => run_reopen(args).await,
        Command::Rm(args) => run_rm(args).await,
        Command::Tags(args) => run_tags(args).await,
        Command::Check(args) => run_check(args).await,
        Command::GcRefs(args) => run_gc_refs(args).await,
        Command::RepairRefs(args) => run_repair_refs(args).await,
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
