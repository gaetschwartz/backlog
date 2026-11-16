use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use backlog::entry::{CommitSha, EntryId, Location};
use backlog::schema::{Entry, LATEST, Resolution};
use backlog::store::render_entry;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use jiff::Timestamp;
use tempfile::{Builder, TempDir};

const FORMAT_VERSION: u32 = 3;
const ARCHIVE_COMPRESSION: Compression = Compression::fast();
const SOURCE_FILES: usize = 20;
const SOURCE_LINES: usize = 200;
const ENTRIES_PER_COMMIT: usize = 20;
const MIN_COMMITS: usize = 2;
const MIN_COMMITS_WITH_ENTRIES: usize = 10;
const FILES_PER_COMMIT: usize = 2;
const COMMIT_SPACING_SECONDS: i64 = 3_600;
const BEHIND_TENTHS: usize = 7;
const BLOCKED_EVERY: usize = 5;
const RESOLVED_EVERY_OTHER: f64 = 0.5;
const FIRST_ADDED: i64 = 1_793_000_000;
const COMMIT_DATE: &str = "2026-11-05T07:00:00Z";
const TAGS: [&str; 6] = ["core", "cli", "storage", "docs", "ci", "net"];
const REMOTE_REF: &str = "refs/remotes/origin/main";
const ID_MULTIPLIER: u64 = 2_654_435_761;
const ID_SPACE: u64 = 1 << 24;
const NOTE_LENGTH: std::ops::RangeInclusive<usize> = 240..=330;
const ISOLATED_PREFIXES: [&str; 3] = ["GIT_", "BACKLOG_", "CLAUDE"];
const ISOLATED_NAMES: [&str; 2] = ["RUST_LOG", "CI"];

const OPENINGS: [&str; 8] = [
    "The retry path swallows the underlying error and only reports a generic timeout to the caller.",
    "This helper clones the whole buffer on every call, which shows up as the top allocation in a profile.",
    "The cache is never invalidated when the configuration is reloaded, so stale values can be served.",
    "Ordering here depends on hash map iteration, which makes the output differ from one run to the next.",
    "The parser accepts an empty segment and then indexes past the end when the input is truncated.",
    "Shutdown does not wait for the background task to flush, so the last batch of records is lost.",
    "The lock is held across an await point, and a slow peer can stall every other request behind it.",
    "Error messages here omit the offending path, which makes the failure hard to diagnose in the field.",
];
const MIDDLES: [&str; 8] = [
    "A regression test should pin the current behaviour before anything is changed.",
    "Measure before optimising, since the hot spot may well be somewhere else entirely.",
    "The fix is small, but the callers in the neighbouring modules need to be audited too.",
    "Consider moving the shared logic into one place and deleting the near copies elsewhere.",
    "Document the invariant next to the type so the next reader does not have to rediscover it.",
    "Check the same pattern in the sibling modules before closing this entry as done.",
    "This was found while reading the code and has not been reproduced on a real workload yet.",
    "The behaviour is intentional in one mode and a bug in the other, so split the two cases.",
];
const CLOSINGS: [&str; 8] = [
    "Low risk, but worth doing before the next release.",
    "Blocks nothing today, though it will get harder to change later.",
    "Pick it up when touching this module for another reason.",
    "Needs a decision on the intended contract before any code moves.",
    "Cheap to fix now and expensive to explain after a bad incident.",
    "A good first task for anyone new to this part of the code base.",
    "Revisit once the surrounding refactor has landed.",
    "Confirm with a benchmark that the change actually helps.",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remotes {
    Absent,
    Present,
    Behind,
}

pub struct Sandbox {
    home: TempDir,
}

fn label(program: &str, args: &[&str]) -> String {
    format!("{program} {}", args.join(" "))
}

fn checked(label: &str, result: io::Result<Output>) -> Output {
    let output = result.unwrap_or_else(|error| panic!("`{label}` could not be spawned: {error}"));
    if !output.status.success() {
        panic!(
            "`{label}` exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    output
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Sandbox {
    pub fn new() -> Self {
        Self {
            home: TempDir::new().expect("create the sandbox HOME"),
        }
    }

    fn command(&self, program: &str, dir: &Path) -> Command {
        let mut command = Command::new(program);
        command.current_dir(dir);
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            let isolated = ISOLATED_PREFIXES
                .iter()
                .any(|prefix| text.starts_with(prefix))
                || ISOLATED_NAMES.contains(&&*text);
            if isolated {
                command.env_remove(&name);
            }
        }
        command
            .env("HOME", self.home.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Benchmark")
            .env("GIT_AUTHOR_EMAIL", "bench@example.invalid")
            .env("GIT_COMMITTER_NAME", "Benchmark")
            .env("GIT_COMMITTER_EMAIL", "bench@example.invalid")
            .env("GIT_AUTHOR_DATE", COMMIT_DATE)
            .env("GIT_COMMITTER_DATE", COMMIT_DATE)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null());
        command
    }

    fn git_command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = self.command("git", dir);
        command
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args);
        command
    }

    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = checked(&label("git", args), self.git_command(dir, args).output());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn git_with_input(&self, dir: &Path, args: &[&str], input: &str) {
        let mut child = self
            .git_command(dir, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| {
                panic!("`git {}` could not be spawned: {error}", args.join(" "))
            });
        child
            .stdin
            .take()
            .expect("git stdin is piped")
            .write_all(input.as_bytes())
            .unwrap_or_else(|error| panic!("`git {}` rejected its input: {error}", args.join(" ")));
        checked(&label("git", args), child.wait_with_output());
    }

    fn git_dated(&self, dir: &Path, args: &[&str], date: &str) -> String {
        let mut command = self.git_command(dir, args);
        command
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
        let output = checked(&label("git", args), command.output());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    pub fn backlog_command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_backlog"), dir);
        command
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        command
    }

    pub fn backlog(&self, dir: &Path, args: &[&str]) -> String {
        let mut command = self.backlog_command(dir, args);
        command.stdout(Stdio::piped());
        let output = checked(&label("backlog", args), command.output());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    pub fn timed(&self, mut command: Command, args: &[&str]) -> (Duration, Output) {
        let started = Instant::now();
        let result = command.output();
        let elapsed = started.elapsed();
        (elapsed, checked(&label("backlog", args), result))
    }
}

pub fn entry_id(index: usize) -> String {
    let mixed = (index as u64 * ID_MULTIPLIER + 1) % ID_SPACE;
    format!("{mixed:06x}")
}

fn is_resolved(index: usize) -> bool {
    let before = (index as f64 * RESOLVED_EVERY_OTHER).floor();
    let after = ((index + 1) as f64 * RESOLVED_EVERY_OTHER).floor();
    after > before
}

fn source_path(file: usize) -> String {
    format!("src/mod_{file:02}.rs")
}

fn source_text(file: usize) -> String {
    (1..=SOURCE_LINES)
        .map(|line| {
            format!(
                "pub fn item_{file:02}_{line:03}(input: u64) -> u64 {{ input.wrapping_mul({}).rotate_left({}) }}\n",
                file * 1000 + line * 7 + 3,
                (file + line) % 63 + 1
            )
        })
        .collect()
}

fn locations(index: usize) -> Vec<Location> {
    let file = |slot: usize| source_path((index * 3 + slot * 7) % SOURCE_FILES);
    let whole = |slot: usize| Location {
        path: file(slot),
        start: None,
        end: None,
    };
    let line = |slot: usize| Location {
        path: file(slot),
        start: Some(1 + (index % 190) as u64),
        end: None,
    };
    match index % 3 {
        0 => {
            let start = 10 + (index % 150) as u64;
            vec![Location {
                path: file(0),
                start: Some(start),
                end: Some(start + 5 + (index % 30) as u64),
            }]
        }
        1 => vec![whole(0), line(1)],
        _ => vec![whole(0), whole(1), line(2)],
    }
}

fn tags(index: usize) -> Vec<String> {
    let mut tags = vec![TAGS[index % TAGS.len()].to_owned()];
    if index.is_multiple_of(2) {
        tags.push(TAGS[(index / 2 + 1 + index % 5) % TAGS.len()].to_owned());
    }
    tags.sort();
    tags.dedup();
    tags
}

fn note(index: usize) -> String {
    let text = format!(
        "{} {} {} Tracked as item {index}.",
        OPENINGS[index % OPENINGS.len()],
        MIDDLES[(index / 8 + index) % MIDDLES.len()],
        CLOSINGS[(index / 64 + index * 3) % CLOSINGS.len()],
    );
    assert!(
        NOTE_LENGTH.contains(&text.len()),
        "fixture note {index} is {} bytes: {text}",
        text.len()
    );
    text
}

fn timestamp(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).expect("fixture timestamp is in range")
}

fn source_commits(entries: usize) -> usize {
    if entries == 0 {
        MIN_COMMITS
    } else {
        MIN_COMMITS_WITH_ENTRIES.max(entries / ENTRIES_PER_COMMIT)
    }
}

fn commit_of_entry(index: usize, entries: usize) -> usize {
    index * source_commits(entries) / entries
}

fn behind_commit(commits: usize) -> usize {
    (commits - 1) * BEHIND_TENTHS / 10
}

fn commit_date(step: usize) -> String {
    let base: Timestamp = COMMIT_DATE.parse().expect("the commit date parses");
    timestamp(base.as_second() + step as i64 * COMMIT_SPACING_SECONDS).to_string()
}

fn touched_files(step: usize) -> impl Iterator<Item = usize> {
    (0..FILES_PER_COMMIT).map(move |slot| (step * step + slot) % SOURCE_FILES)
}

fn blockers(index: usize) -> Vec<EntryId> {
    if index % BLOCKED_EVERY != BLOCKED_EVERY - 2 {
        return Vec::new();
    }
    let mixed = index as u64 * ID_MULTIPLIER;
    let first = (mixed % index as u64) as usize;
    let mut chosen = vec![first];
    if (index / BLOCKED_EVERY).is_multiple_of(2) {
        let skip = 1 + (mixed / 7) as usize % (index - 1);
        chosen.push((first + skip) % index);
    }
    let mut ids: Vec<String> = chosen.into_iter().map(entry_id).collect();
    ids.sort();
    ids.into_iter().map(EntryId::new).collect()
}

fn entry_text(index: usize, added_sha: &str, resolved_sha: &str) -> String {
    let resolution = is_resolved(index).then(|| Resolution {
        resolved: timestamp(FIRST_ADDED + 86_400 + index as i64),
        resolved_at_commit: CommitSha::new(resolved_sha),
        note: (index % 4 == 1).then(|| "Fixed in a follow-up change.".to_owned()),
    });
    let entry = Entry {
        schema: LATEST,
        id: EntryId::new(entry_id(index)),
        added: timestamp(FIRST_ADDED + index as i64),
        added_at_commit: CommitSha::new(added_sha),
        tags: tags(index),
        priority: 1 + (index % 5) as i64,
        note: note(index),
        blocked_by: blockers(index),
        seal: String::new(),
        locations: locations(index),
        resolution,
    }
    .sealed();
    render_entry(&entry).expect("render a fixture entry")
}

fn config_text() -> String {
    let tags: Vec<String> = TAGS.iter().map(|tag| format!("{tag:?}")).collect();
    format!(
        "schema = 2\nmin_version = {:?}\ntags = [{}]\ntags_required = 1\n",
        env!("CARGO_PKG_VERSION"),
        tags.join(", ")
    )
}

fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create a fixture directory");
    }
    fs::write(path, text).unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
        PathBuf::from,
    )
}

fn archive_dir() -> PathBuf {
    target_dir().join("bench-fixtures")
}

pub fn archive_path(entries: usize) -> PathBuf {
    archive_dir().join(format!(
        "fixture-v{FORMAT_VERSION}-backlog{}-schema{LATEST}-n{entries}.tar.gz",
        env!("CARGO_PKG_VERSION")
    ))
}

fn generate(sandbox: &Sandbox, entries: usize, archive: &Path) {
    let started = Instant::now();
    let directory = archive_dir();
    fs::create_dir_all(&directory).expect("create the fixture archive directory");
    let scratch = Builder::new()
        .prefix("generate-")
        .tempdir_in(&directory)
        .expect("create the fixture generation directory");
    let repo = scratch.path().join("repo");
    fs::create_dir(&repo).expect("create the fixture repository directory");
    sandbox.git(&repo, &["init", "-q", "-b", "main", "--template="]);
    for file in 0..SOURCE_FILES {
        write_file(&repo.join(source_path(file)), &source_text(file));
    }
    let commits = source_commits(entries);
    let mut shas: Vec<String> = Vec::with_capacity(commits);
    for step in 0..commits {
        if step > 0 {
            for file in touched_files(step) {
                append_line(&repo.join(source_path(file)), file, step);
            }
        }
        sandbox.git(&repo, &["add", "-A"]);
        sandbox.git_dated(
            &repo,
            &["commit", "-q", "-m", &format!("change sources {step}")],
            &commit_date(step),
        );
        shas.push(sandbox.git(&repo, &["rev-parse", "HEAD"]).trim().to_owned());
    }
    let backlog = repo.join("backlog");
    write_file(&backlog.join(".config.toml"), &config_text());
    let mut refs = String::new();
    for index in 0..entries {
        let id = entry_id(index);
        let added = &shas[commit_of_entry(index, entries)];
        let resolved = &shas[(commit_of_entry(index, entries) + 1).min(commits - 1)];
        write_file(
            &backlog.join(format!("{id}.toml")),
            &entry_text(index, added, resolved),
        );
        refs.push_str(&format!("create refs/backlog/{id}/{added} {added}\n"));
    }
    sandbox.git_with_input(&repo, &["update-ref", "--stdin"], &refs);
    sandbox.git(&repo, &["add", "backlog"]);
    sandbox.git_dated(
        &repo,
        &["commit", "-q", "-m", "add the backlog"],
        &commit_date(commits),
    );
    sandbox.git(&repo, &["repack", "-q", "-a", "-d"]);
    let head = sandbox.git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    sandbox.git(&repo, &["update-ref", REMOTE_REF, &head]);
    let partial = directory.join(format!(
        "{}.partial-{}",
        archive
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("fixture"),
        std::process::id()
    ));
    pack(&repo, &partial);
    fs::rename(&partial, archive).expect("move the fixture archive into place");
    eprintln!(
        "fixture {entries}: generated {} ({} bytes) in {:.1?}",
        archive.display(),
        fs::metadata(archive).map(|meta| meta.len()).unwrap_or(0),
        started.elapsed()
    );
}

fn append_line(path: &Path, file: usize, step: usize) {
    let mut handle = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap_or_else(|error| panic!("open {}: {error}", path.display()));
    writeln!(
        handle,
        "pub fn patch_{file:02}_{step:04}(input: u64) -> u64 {{ input.wrapping_add({step}) }}"
    )
    .unwrap_or_else(|error| panic!("append to {}: {error}", path.display()));
}

fn pack(repo: &Path, archive: &Path) {
    let file = fs::File::create(archive)
        .unwrap_or_else(|error| panic!("create {}: {error}", archive.display()));
    let mut builder = tar::Builder::new(GzEncoder::new(file, ARCHIVE_COMPRESSION));
    builder
        .append_dir_all(".", repo)
        .unwrap_or_else(|error| panic!("archive {}: {error}", repo.display()));
    builder
        .into_inner()
        .and_then(GzEncoder::finish)
        .unwrap_or_else(|error| panic!("finish {}: {error}", archive.display()));
}

fn unpack_archive(archive: &Path, destination: &Path) {
    let file = fs::File::open(archive)
        .unwrap_or_else(|error| panic!("open {}: {error}", archive.display()));
    tar::Archive::new(GzDecoder::new(file))
        .unpack(destination)
        .unwrap_or_else(|error| panic!("unpack {}: {error}", archive.display()));
}

pub struct Workspace {
    dir: TempDir,
    pub entries: usize,
    pub ids: Vec<String>,
    commits: Vec<String>,
    head: String,
    remotes: Cell<Remotes>,
}

impl Workspace {
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn backlog_dir(&self) -> PathBuf {
        self.path().join("backlog")
    }

    pub fn entry_file(&self, id: &str) -> PathBuf {
        self.backlog_dir().join(format!("{id}.toml"))
    }

    fn pin_commit(&self, index: usize) -> &str {
        &self.commits[commit_of_entry(index, self.entries)]
    }

    pub fn pin_ref(&self, index: usize) -> String {
        format!(
            "refs/backlog/{}/{}",
            self.ids[index],
            self.pin_commit(index)
        )
    }

    pub fn set_remotes(&self, sandbox: &Sandbox, remotes: Remotes) {
        if self.remotes.get() == remotes {
            return;
        }
        match remotes {
            Remotes::Present => {
                sandbox.git(self.path(), &["update-ref", REMOTE_REF, &self.head]);
            }
            Remotes::Behind => {
                let tip = &self.commits[behind_commit(self.commits.len())];
                sandbox.git(self.path(), &["update-ref", REMOTE_REF, tip]);
            }
            Remotes::Absent => {
                sandbox.git(self.path(), &["update-ref", "-d", REMOTE_REF]);
            }
        }
        self.remotes.set(remotes);
    }

    pub fn entry_files(&self) -> usize {
        fs::read_dir(self.backlog_dir())
            .expect("read the backlog directory")
            .filter_map(Result::ok)
            .filter(|item| !item.file_name().to_string_lossy().starts_with('.'))
            .count()
    }

    pub fn assert_entry_files(&self, expected: usize) {
        let found = self.entry_files();
        assert_eq!(
            found, expected,
            "the benchmark left {found} entry files, expected {expected}"
        );
    }

    pub fn forget_created(&self, sandbox: &Sandbox, id: &str) {
        let refs = sandbox.git(
            self.path(),
            &[
                "for-each-ref",
                "--format=%(refname)",
                &format!("refs/backlog/{id}"),
            ],
        );
        for name in refs.lines() {
            sandbox.git(self.path(), &["update-ref", "-d", name]);
        }
        fs::remove_file(self.entry_file(id))
            .unwrap_or_else(|error| panic!("remove the created entry {id}: {error}"));
    }

    pub fn restore(&self, sandbox: &Sandbox, index: usize, text: &[u8]) {
        let id = &self.ids[index];
        fs::write(self.entry_file(id), text)
            .unwrap_or_else(|error| panic!("restore entry {id}: {error}"));
        sandbox.git(
            self.path(),
            &["update-ref", &self.pin_ref(index), self.pin_commit(index)],
        );
    }
}

pub struct Fixtures {
    pub sandbox: Sandbox,
    prepared: RefCell<HashSet<usize>>,
    verified: RefCell<HashSet<usize>>,
    shared: RefCell<HashMap<usize, Rc<Workspace>>>,
}

impl Default for Fixtures {
    fn default() -> Self {
        Self::new()
    }
}

impl Fixtures {
    pub fn new() -> Self {
        Self {
            sandbox: Sandbox::new(),
            prepared: RefCell::default(),
            verified: RefCell::default(),
            shared: RefCell::default(),
        }
    }

    fn ensure_archive(&self, entries: usize) -> PathBuf {
        let archive = archive_path(entries);
        if self.prepared.borrow_mut().insert(entries) {
            let forced = std::env::var_os("BACKLOG_BENCH_REGEN").is_some_and(|value| value == "1");
            if forced || !archive.exists() {
                generate(&self.sandbox, entries, &archive);
            }
        }
        archive
    }

    fn unpack(&self, entries: usize, archive: &Path) -> Workspace {
        let dir = TempDir::new().expect("create a fixture destination");
        unpack_archive(archive, dir.path());
        let git = |args: &[&str]| self.sandbox.git(dir.path(), args);
        git(&["update-index", "-q", "--refresh"]);
        let head = git(&["rev-parse", "HEAD"]).trim().to_owned();
        let mut commits: Vec<String> = git(&["rev-list", "--reverse", "--first-parent", "HEAD"])
            .lines()
            .map(str::to_owned)
            .collect();
        commits.pop();
        assert_eq!(
            commits.len(),
            source_commits(entries),
            "the fixture holds an unexpected number of source commits"
        );
        Workspace {
            dir,
            entries,
            ids: (0..entries).map(entry_id).collect(),
            commits,
            head,
            remotes: Cell::new(Remotes::Present),
        }
    }

    pub fn extract(&self, entries: usize) -> Workspace {
        let archive = self.ensure_archive(entries);
        let started = Instant::now();
        let workspace = self.unpack(entries, &archive);
        if self.verified.borrow_mut().insert(entries) {
            eprintln!("fixture {entries}: extracted in {:.1?}", started.elapsed());
            self.verify(&workspace);
        }
        workspace
    }

    pub fn shared(&self, entries: usize) -> Rc<Workspace> {
        if let Some(found) = self.shared.borrow().get(&entries) {
            return Rc::clone(found);
        }
        let workspace = Rc::new(self.extract(entries));
        self.shared
            .borrow_mut()
            .insert(entries, Rc::clone(&workspace));
        workspace
    }

    fn verify(&self, workspace: &Workspace) {
        let dir = workspace.path();
        let listed = self.sandbox.backlog(dir, &["list", "--all", "-r"]);
        let records: Vec<serde_json::Value> =
            serde_json::from_str(&listed).expect("`list --all -r` prints a JSON array");
        assert_eq!(
            records.len(),
            workspace.entries,
            "`list --all -r` returned {} entries, expected {}",
            records.len(),
            workspace.entries
        );
        for remotes in [Remotes::Present, Remotes::Behind, Remotes::Absent] {
            workspace.set_remotes(&self.sandbox, remotes);
            let started = Instant::now();
            let report = self.sandbox.backlog(dir, &["check", "-r"]);
            let findings: Vec<serde_json::Value> =
                serde_json::from_str(&report).expect("`check -r` prints a JSON array");
            let errors = findings
                .iter()
                .filter(|finding| finding["level"] == "error")
                .count();
            assert_eq!(
                errors, 0,
                "`check -r` reports errors on a healthy fixture: {report}"
            );
            eprintln!(
                "fixture {}: check {remotes:?} took {:.1?} with {} findings",
                workspace.entries,
                started.elapsed(),
                findings.len()
            );
            for finding in &findings {
                let message = finding["message"].as_str().unwrap_or_default();
                let shown: String = message.chars().take(160).collect();
                eprintln!(
                    "fixture {}:   {} {shown}",
                    workspace.entries, finding["level"]
                );
            }
        }
        workspace.set_remotes(&self.sandbox, Remotes::Present);
    }
}
