# backlog design

`backlog` is a single native binary that keeps a project backlog as one sealed TOML file per entry, with the commit
each entry was written against pinned by a git ref so cited lines can be shown after the code has moved. It replaces
the Nushell tool `backlog-nu` (same commands, new on-disk format, one explicit data migration).

## Decisions

- **Format: TOML, not NUON.** `backlog/<id>.toml` per entry, `backlog/.config.toml` for the config. TOML is parsed and
  written by `toml` through serde into typed structs (`schema::Entry`, `Config`); there is no dynamic value layer, so most of the
  old per-field validation became the type system plus one `Entry::validate`. NUON was dropped from the normal path
  because it needed the Nushell crate stack (nu-protocol, nu-parser, nu-engine: a large share of the build time and of the
  binary) to read a 10-field record. The NUON reader survives only in `src/migrate/legacy.rs` behind the default-on cargo
  feature `legacy-migrate`.
- **One entry line.** `display::entry_line(id, priority, note)` is the only place that renders `` `<id>` (P<priority>) <summary> ``
  (summary: first non-empty line of the note, whitespace collapsed, at most 72 characters, `…` when cut). Humans and
  agents read it from `create` (`recorded <line>` on stderr; stdout stays the bare id for scripts), from `edit`, `resolve`,
  `reopen`, `rm` and `tags rename` (`<verb> <line>` on stdout), from the first line of `show` (after a seal `WARNING`), and
  from the `line` field of `list -r`, `search -r` and `show -r`. The `list`/`search` table is a different layout and is
  untouched. `rules/backlog.md` tells agents to quote these lines instead of formatting their own.
- **Raw output is JSON** (`-r`): `list -r`, `search -r`, `show -r`, `check -r` print JSON on stdout. It is the format every
  tool can read (`jq`, `nu from json`, scripts).
- **Seal**: lowercase hex SHA-256 of the compact JSON of the entry without `seal`, fields in a fixed order
  (`schema, id, added, added_at_commit, tags, priority, locations, note, blocked_by, status, resolved,
  resolved_at_commit, resolution`; the last three are skipped while the entry is open), `added` as RFC 3339 UTC. Each
  schema keeps its own formula (schema 1 sealed `area` where schema 2 seals `tags`, and had no status fields). It
  covers values, not file formatting, so reformatting or reordering keys keeps it valid and any value change breaks it.
  **Purpose:** the seal is an integrity checksum that detects changes made outside the tool (hand edits, bad merges,
  tools that rewrite files). It is not a security boundary: whoever can write the file can recompute it, and the code
  does not pretend otherwise. What stops an agent from editing entries is the Claude Code guard (below) and the review of
  `git diff`; `edit --adopt` and `migrate` are the user's to approve, and the guard turns an agent's attempt into an `ask`.
  The seal is printed by `-r` (with `seal_ok`), so agents are told never to copy or recompute one, not never to read one.
  Reads report failures instead of hiding them: `list`/`search` mark the row ` [SEAL MISMATCH]` and print a count,
  `show` starts with a `WARNING` line, `-r` rows always carry `seal_ok`.
- **Time** is `jiff::Timestamp` (UTC, whole seconds when written); display converts to the system zone.
- **Schema chain**: `src/schema/` holds one frozen module per schema (`v1`: `EntryV1`, `deny_unknown_fields`, its own seal
  and `upgrade`) and the latest (`v2`: `Entry`, the type the rest of the code uses). Reading peeks `schema`, parses the
  frozen struct, verifies the seal with that schema's formula, and folds the upgrades; when the stored seal does not
  verify, the upgraded entry keeps the stale seal so validation still reports it. Reads never write; every mutation
  rewrites only its own file on the latest schema. `check` warns about outdated schemas, never errors. `.config.toml`
  has its own `schema` (missing = 1); `areas` is read as closed `tags` plus `tags_required = 1`. `locations` may be empty only for entries migrated from the legacy schema 1 (the
  show output flags them); `create` and an edit that passes locations require at least one.
- **Globs and scope**: one matcher (`src/scope.rs`, `globset` with `literal_separator(true)`, so `*` stays in a directory
  and `**` crosses) is compiled from the vocabulary and serves `create` inference, the `out_of_scope` policy, `tags --of`
  and `list/search --glob`. Locations are matched as stored (repo-relative); a location without a line range is also
  tried with a trailing `/`, so a directory matches `dir/**`. Inference is the union of every tag whose globs match any
  location, unioned with the explicit tags; `edit` never infers. A tag with globs is justified when at least one location
  matches; otherwise `allow` is silent, `warn` writes to stderr and `deny` refuses on `create`/`edit` (only when tags or
  locations change, judged on the resulting entry). `check` turns `warn` and `deny` into warnings, never errors, so a
  config edit cannot retroactively fail sealed entries. Tags without globs are never policed. The same holds for the
  vocabulary itself: it is enforced only on tags being added (`create --tags`, the new names in `edit --tags`), so
  narrowing it later cannot make `resolve`, `reopen` or an `edit` of other fields fail on an old entry; `check` warns
  (one warning per tag, on `.config.toml`, naming the entries: `tag "x" is no longer in the configured tags (N entries:
  ids); restore it in .config.toml or run backlog tags rename x <new>`), and `tags rename OLD NEW` moves the vocabulary and
  every entry that carries the tag together (`toml_edit` keeps the comments; each entry is re-sealed under its lock).
  When a closed vocabulary exists but no longer lists OLD, NEW is appended to it in the vocabulary's own form (list,
  table or inline table), so the entries and the config agree again.
- **Resolve instead of remove**: finished work is `resolve`d (`status`, `resolved`, `resolved_at_commit` = `HEAD`, optional
  `resolution` note, all sealed) so the history and the pin refs stay; `rm` is for mistakes. `list`/`search` default to
  open entries (`--resolved`, `--all`). The model is `Option<Resolution>`, so an open entry cannot carry stray fields.
  Resolving or reopening is idempotent: the second call is a notice and writes nothing. Several ids are handled one by
  one, each reported, so a failure does not undo the rest.
- **Dependencies are a query over `blocked_by`**: nothing reverse is stored. `blocks:` in `show` and the `rm` dependents
  warning scan all entries; `--ready` / `--blocked` treat a resolved blocker as not blocking and a missing id as blocking;
  `check` runs a depth-first search for cycles (ids sorted, each cycle rotated to its smallest id, reported once) and
  reports them as errors. `edit --blocked-by` and `edit --adopt` also refuse a write after which the edited entry lies on a
  cycle (shortest one, reported like `check`, with the blocker to drop); a cycle elsewhere does not block the edit. The other
  entries are read after the edited entry's lock is taken, so a concurrent edit of another entry can still close a cycle;
  `check` is the backstop. Self-references are already rejected per entry.
- **Migrate**: `backlog migrate [--dry-run] [-r]` always exists; only the NUON step in front of it is behind
  `legacy-migrate`. It plans first (config change, entries to upgrade / already current / skipped) and applies per file under
  the entry lock with an atomic write, re-reading and re-classifying inside the lock. Entries are classified with the
  read-verify-upgrade path: a v1 entry is upgraded only when its v1 seal verifies and the upgraded entry passes the full
  validation (tags charset, `tags_required`, closed vocabulary) against the config being written; otherwise it is skipped
  untouched with the reason and the exit status is non-zero (the user decides with `edit` or `--adopt`). `resolve` and
  `reopen` run the same validation before re-sealing and refuse with the problems. A schema newer than the binary aborts before
  any write. The config chain (`src/migrate/config_chain.rs`) mirrors the entry chain: one frozen step per schema,
  applied to a `toml_edit` document so comments and `[install]` survive; a future schema adds one step. `min_version` is
  raised only when something is upgraded or a stamped file is written. Reads and `check` never run it; pin refs are keyed on id and commit and are not
  touched. It is idempotent, and `--dry-run` takes no locks and writes nothing.
  `migrate` ends with `finished with N entries skipped` (exit 1) and one hint when entries were skipped.
  `migrate` also refreshes the files `init` manages (skill, rule, git hook, and backlog's own entries in
  `.claude/settings.json`), for the features recorded `true` in `[install]`, from the same planners `init` uses
  (`src/init/refresh.rs` wraps `skill::plan_file`, `git_hook::plan` and `claude::plan`; there is no second copy of the
  managed text). Data first, then files, written with `init`'s atomic writer; `--no-files` skips them. A file counts as
  managed when `init` would overwrite it (the skill and rule carry their marker, the hook its marker; for settings,
  only the entries whose command is backlog's).
  **Managed-file stamps** (`src/init/stamp.rs`): the skill, the rule and the git hook carry a version stamp line
  (`<!-- backlog-version: X.Y.Z -->`, `# backlog-version: X.Y.Z`), filled from a `@VERSION@` placeholder in the embedded
  template. Freshness compares the file with the rendered template after dropping the stamp line and normalising line
  endings: equal is `up_to_date` whatever the stamp (a release bump alone changes nothing, and a CRLF checkout under
  `core.autocrlf` does not warn); different with a newer stamp is `left_untouched` (written by a newer binary, never
  downgraded); different with the same stamp is `modified` (a local edit, left alone, restored by `--force-skill` or by
  `init` for the hook); different with an older or missing stamp is `update`. A rewrite keeps the file's own line
  endings. Anything else foreign or linked is `left_untouched`, never forced, without a non-zero exit. `check` shares the
  planners and warns (never errors) for `update` and `modified`, and stays silent when the feature is off, the file is
  absent, it is foreign, or it is newer. `check` also warns when `[install] git_hook` is true and the clone has no
  pre-commit hook (git does not version hooks); it is silent when `CI` is set.
- **Pin refs** keep the old naming: `refs/backlog/<id>/<added_at_commit>` points at the commit and keeps it alive.
  `check` reports them in aggregate (one warning each for refs missing locally, pins missing from the clone, pins on no
  remote branch) so a fresh clone does not drown the output; a ref whose value differs from the commit in its name is an
  error and `repair-refs` repoints it.
- **Pin chooser and `repin`** (`src/repin.rs`). A pin on an unpushed commit is unreadable to every other clone and to
  you after a squash. `create` and `edit` with locations call `choose_pin`: with no remote-tracking branches, or when
  `HEAD` is on one, pin `HEAD` (repositories without remotes behave as before); otherwise pin the merge-base with a
  remote branch (the upstream of `HEAD`, then `origin/HEAD`, then the other remote-tracking branches, first that has a
  merge-base) when every cited file has the same blob there and at `HEAD`; otherwise pin `HEAD` and print
  `note: pinned to <sha>, which is not on any remote branch; run backlog repin after it is merged`. `repin` is the
  repair: for open entries whose pin is missing from the clone or on no remote branch (`pin_standing`: missing commit,
  off-remote, settled) it first asks `choose_pin` for the entry's own locations and defers the entry when the answer is
  still off-remote (`not repinned yet: HEAD is not on a remote branch; push or merge first`; when every target is deferred
  the command prints `nothing to repin yet: ...` and exits 0), so it never pins an unpushed `HEAD`. Otherwise it runs
  `locate`, requires every location to come back `unchanged` (moved lines update the stored locations), re-runs
  `choose_pin` on the translated locations (deferring again if that is off-remote), validates them at the new pin, and
  writes the entry and the new ref under the entry lock. What it cannot do alone (pinned commit not in the clone, lines
  edited or deleted) is reported with the exact `backlog edit <id> <locations>` command and exit status 1. `added` never
  changes. `check` shares the logic: it warns about an off-remote pin only when `choose_pin` for that entry would now
  return a remote commit, excludes entries whose pinned commit is absent from the "no local pin ref" warning (nothing can
  recreate those), and gives resolved entries no pin warning beyond a missing ref when the commit exists.
- **gc-refs sources**: a pin ref survives when its id has an entry file anywhere gc can see: the working tree, the index
  and `HEAD` of the current checkout, every local branch, every remote-tracking branch, the HEAD, index and working tree
  of other worktrees, and every stash (the stash commit with its index and untracked parents). The decision is per id,
  not per commit, so a surviving id keeps all its refs; the number kept only because of another branch, worktree or
  stash is reported.
- **Discovery** (`src/dir.rs`, `find_upward` and `locate_with`) is one filesystem-only function used by the CLI, `init`,
  `migrate` and the hooks: `BACKLOG_PATH`, else a walk up from the start directory where each ancestor is tried for a
  pointer file `.backlog.toml` (`dir = "<relative path>"`, relative to the pointer's directory, validated: relative,
  inside that directory, target has `.config.toml`) and then for `backlog/.config.toml`, stopping after the first
  directory that contains `.git`. The pointer lets a non-default directory be found from anywhere without an
  environment variable; `init --dir` writes it at the top level, it is tracked like any file, `min_version` is raised,
  and a second backlog or a contradiction with an existing pointer is refused. The hooks wrap it in
  `discover_backlog_dir`, which turns a broken pointer into "no backlog" because a hook must fail open. Commands that
  need a backlog (everything but `init`, `self`, `hook`) fail with `no backlog found from <cwd> (looked for
  backlog/.config.toml or .backlog.toml upward)`, plus `; not inside a git repository` outside one. `migrate` fails the
  same way; its own lookup additionally accepts a `backlog/` directory that holds a legacy `.config.nuon`.
- **Id resolution** (`src/ids.rs`): an exact match, then a case-insensitive one, then a unique prefix of at least three
  characters; ambiguous and too-short inputs are errors. Output always uses the canonical id. `--blocked-by` goes
  through the same function (an input matching nothing is kept verbatim so validation names it), and the merge-conflict
  check in `cli.rs` resolves ids first so it looks at the right file.
- **Path normalisation** (`src/pathspec.rs`): one `PathBase` (the repository root, the same root canonicalised, and the
  cwd relative to it) turns what the user typed (`./x`, backslashes, an absolute path inside the repository, a path
  relative to a subdirectory) into the stored form, repository-relative with forward slashes. A location tries the
  repository-relative reading first, then the cwd-relative one, and takes the first that exists at `HEAD`; the stored
  form is announced on stderr when it differs from the argument. `list/search --path/--glob` and `tags --of` use the same
  base and match when any form matches (`tags --of` errors for a path missing at `HEAD`). An untracked path, or one that
  differs only in case from a tracked one, gets a specific message.
- **Dirty files** (`src/resolve.rs`, `map_to_head`): cited lines are working-tree lines. `git diff HEAD -U0` gives the
  hunks; a cited range maps to `HEAD` line numbers when it lies entirely in unchanged text (hunks above it shift it by
  removed minus added lines) and is refused when it touches an added, changed or deleted-through line. The stored
  numbers are `HEAD` numbers, and a shifted location is announced (`... (lines 10-12 at HEAD)`). A file that is not in
  `HEAD` is refused: the pin is a commit, and there is nothing in it to cite. A bare path always works on a tracked file.
- **Duplicates and overlaps** (`src/duplicates.rs`): `create` refuses a note equal after trimming to that of an open
  entry with the same set of locations (`--allow-duplicate` overrides). Open entries whose locations overlap (same path
  and intersecting ranges, a whole-file location overlapping everything in the file) are printed as `note:` lines, at
  most three, and never block.
- **Merge conflicts** (`src/conflict.rs`): an entry file is conflicted when `git ls-files -u` has unmerged stages for it
  or the file carries conflict markers. `check` reports an error with a recipe; `show`, `edit`, `resolve`, `reopen` and
  `repin` refuse with the same recipe (`rm` refuses only a content conflict, because for an entry removed on one side
  and edited on the other, `rm` is one of the two ways out, and it also runs `git rm --cached` on the path so the
  deletion is staged and the conflict clears); `list` and `search` skip such entries and name them.
- **Resolved-in commit** (`show`): `resolved_at_commit` is sealed and stays what it was, `HEAD` when `resolve` ran. The
  `resolved: <time> in <sha>` line (`resolved_in_commit` in `-r`) is derived: the oldest commit in the entry file's
  history from which the current resolution timestamp is continuously present, or `(not committed yet)`.
- **Locks**: `<git common dir>/backlog/locks/<id>.lock` (atomic `mkdir`, pid file, stale detection). Liveness of the
  holder is a real process check on Unix (`kill -0`) and on Windows (`OpenProcess`, `GetExitCodeProcess`), so a lock
  held by a dead process is broken at once; a lock without a readable pid gets a short grace period, and one older than
  two minutes is stale. The earlier `backlog-nu/locks` directory is abandoned.
- **Env**: `BACKLOG_PATH` selects the backlog directory (see Discovery).
- **Version gate**: `.config.toml` may hold `min_version`; every command that finds a backlog (`locate_checked` in
  `cli.rs`, `Config::parse` in `migrate`) refuses with an install hint when the running binary is older, and an entry on
  a schema newer than the binary makes the reading commands fail with the same hint. The Claude Code hooks and the git
  pre-commit hook stay fail-open and print one stderr line saying the check is skipped. Writing something an older
  binary would misread raises `min_version`: `init --dir` (the pointer file) and `migrate` (a stamped managed file).
- **`locate` translates pinned locations to `HEAD`** (`src/locate.rs`, never called from `list`). Per file it runs one
  `git blame --reverse -M -C -w --line-porcelain -L 1,N <pinned>..HEAD -- <path>` and parses the porcelain output: for each
  line of the pinned file, the first token of the header is the last commit where the line still existed unchanged, then its
  line number there; when that commit is `HEAD` the line survives at that position and the `filename` field gives its
  path. The path with the most surviving lines (the original path when it still has any) is the file's new home. Each
  location is then resolved on the per-line map: all lines surviving contiguously is `unchanged`; some surviving with others
  edited or inserted between is `modified` over the surviving span (an end deleted shrinks the range); no line surviving
  is looked up between the nearest surviving neighbours above and below (file boundaries stand in for missing ones): a gap
  there means lines replaced the old ones (`modified`, reporting the gap), no gap means `deleted`; a file with no
  surviving line at all is `deleted` (or `file-deleted` when the path is gone from `HEAD`), never guessed. The commit named
  for `modified` and `deleted` is the child of the last-seen commit on `git rev-list --ancestry-path --parents`
  toward `HEAD`; for `file-deleted` it is the oldest commit of `git log --reverse --diff-filter=D <pinned>..HEAD -- <path>`. A moved-away file whose
  surviving lines (found by `-C`) are under half of the original is `file-deleted` with those lines' file as destination,
  except for locations whose own lines survive. Path-only locations use `git diff -M --name-status -z`: a rename gives the new path, a directory
  follows its files when all of them were renamed under one directory.
  **Fallback** when the pinned commit is not an ancestor of `HEAD`: the same rename table plus `git diff -U0 -M -w <pinned> HEAD
  -- <old> <new>` (`-w` like the blame, so whitespace-only edits agree); the hunk headers (`@@ -a,b +c,d @@`, parsed by one function) shift the lines, lines inside a hunk's old
  side are gone, and everything is flagged `approximate`.
  Every git call runs with `core.quotepath=false`; the names still C-quoted by git (tab, quote, backslash, newline) are decoded
  by one function. A location that cannot be translated is reported as status `error` with a `message`, and does not stop
  the entry's other locations (exit status 1 for `locate`; `show --now` prints the line and succeeds). Whether the pinned
  commit is an ancestor of `HEAD` is `git merge-base --is-ancestor`: exit 1 means no, any other failure is an error.
  Limits: rename and copy detection are git heuristics (a file rewritten past git's similarity threshold is a delete plus
  an add and is reported as such), `-w` makes whitespace-only edits count as unchanged, only committed history is
  considered (the working tree is ignored), and in merge-heavy history the removing commit is the first child found
  on the ancestry path, which may be a merge.
- **Install record** in `.config.toml` under `[install]` (booleans: `git_hook`, `claude_hook`, `skill`). An obsolete `justfile` key (from releases that shipped a Justfile module) still parses and is otherwise ignored, as are any leftover `backlog.Justfile` and `mod backlog` line.

## Module layout

`lib` (the module list; `main` is the binary entry), `dir` (discovery, pointer file, paths, env), `ids` (id resolution), `pathspec` (path normalisation), `duplicates`, `conflict` (merge conflicts in entry files), `repin` (pin chooser, `repin`), `config` (typed `.config.toml`), `version`, `error` (oopsie enums; display is a short label, the
reporter prints the cause chain and `help` lines), `entry` (ids, commits, locations), `schema` (`v1` frozen, `v2` latest: entry type, validation, seal, read-verify-upgrade), `vocab` (tag vocabulary, normalisation), `scope` (glob matcher compiled from the vocabulary: inference, `out_of_scope`, `--glob`), `tags` (the `tags` command), `store` (read/write entries,
atomic writes), `git` (tokio subprocess wrapper) + `batch` (persistent `git cat-file --batch` processes behind it), `repo` (git root + backlog dir relative path), `lock`, `conc`
(bounded concurrency), `refs` (pin ref maintenance: gc, repair, unpin), `resolve` (location resolution at a commit),
`check`, `display` (the entry line), `ops` (create, rm), `edit` (edit, adopt), `lifecycle` (resolve, reopen), `deps` (blockers, dependents, cycles), `query` (filters, sort, time parsing, list rendering), `show`, `locate` (`blame`, `hunk`, `range`, `changes` parsers and the pure range resolution),
`guard` (`backlogs`, `powershell`) + `hook` + `fingerprint` (Claude Code hooks), `init` (repository setup; `pointer`, `stamp`, `refresh`, `skill`, `git_hook`, `claude`), `selfcmd` (`self install|update`) + `net` (the HTTP client and GitHub release requests it uses),
`migrate` (`backlog migrate`: config chain, entry upgrade; `legacy` and `nuon` behind `legacy-migrate` for NUON repositories), `cli` (clap), `report` (error rendering), `main`.

## Subtle behaviours kept from the Nushell tool

- `check` findings are sorted by level, place, message; exit 1 on any error; the orphan-ref logic (an entry that has
  pin refs but no file is an error only when this branch tracks the file, a warning when another branch or worktree still
  names the refs, i.e. an uncommitted `rm`).
- `rm` keeps a pin ref while another local branch tip or worktree HEAD still names the commit in that entry's file.
- `gc-refs` deletes the refs of ids nothing names (see "gc-refs sources"); `repair-refs` recreates missing refs for entries in the tree or index and repoints a ref whose value differs from the commit in its name.
- `list`/`search` skip unreadable files with a stderr notice; `show` and `rm` fail naming the file.
- `list` text: first line of the note, truncated at 100 bytes on a character boundary with an ellipsis.
- `--since`/`--until`: a duration (`7day`, `2wk`) or a date parsed with `dtparse` (the parser Nushell uses for
  `into datetime`); a bare `--until` date means the end of that local day.
- `-n` must be non-negative; clap usage errors exit 1, as every failure of the old tool did.

## Hooks

- git: a POSIX `sh` shim in `<common git dir>/hooks/pre-commit` runs `backlog hook pre-commit <backlog dir>`; it fails
  open (prints one line, exit 0) when `backlog` is not on `PATH`, by design, since a hook that failed there would fail
  every commit; a foreign hook is chained first.
- Claude Code: `backlog hook pre` (the guard) and `backlog hook post` (advisory check after a change). Both are in
  `.claude/settings.json`, merged with serde_json. Their commands are POSIX `sh` wrappers (`command -v backlog || ...;
  exec backlog hook ...`): Claude Code runs hook commands in Git Bash on Windows by default and falls back to PowerShell
  only when Git Bash is missing, where the wrapper does not parse. The entries set no `shell` field.
- the skill and the rule are written to `.claude/skills/backlog/SKILL.md` and `.claude/rules/backlog.md` (embedded in the
  binary, stamped).

### The guard (`backlog hook pre`)

The guard is target-centric: the question is whether the call writes an entry file, not which tool it is. The
PreToolUse matcher is `*` and `pre_is_inert` skips calls that carry neither a command nor a path field.

- **Discovery.** The backlog is found with the CLI's discovery, from the payload `cwd` first (it follows the agent's
  `cd`), then `CLAUDE_PROJECT_DIR`, so a session started in a subdirectory or a parent of the repository is guarded. A
  broken pointer or no backlog means nothing is guarded.
- **Path tools.** `Edit`, `Write`, `MultiEdit`, `NotebookEdit` and MCP tools are checked on `file_path`, `path`, `relative_path`, `notebook_path`, `paths`, `source` and `destination`,
  resolved against the payload `cwd` and symlinks; a match on `<backlog dir>/<id>.toml` denies. An MCP tool is guarded
  when its name contains a write verb (`WriteVerb`, plus `set` as a whole word) or when no word of it starts with a
  read-like verb (`ReadVerb`: read, get, list, find, view, show, display, preview, open, upload, attach, inspect,
  screenshot, ...); a read-named tool without a write verb is passive even with an entry path. `replace_in_files` is
  denied when its scope (`relative_path` and `paths_include_glob`) covers the entries. A `mode` that starts with a read verb makes
  the call a read.
- **Shell tools.** `Bash` and `PowerShell` (and MCP tools named for a shell) go to a classifier per dialect: POSIX
  commands (`src/guard.rs`) and PowerShell (`src/guard/powershell.rs`), both tokenizing the command, resolving
  variables it can, and checking each command's targets against an allowlist of read-only commands and a list of
  mutating ones. Interpreter one-liners (`node -e`, `python -c`) that name an entry file are scanned for write-like words,
  `powershell -c` is classified as a nested command, and `-EncodedCommand` is denied whenever a backlog is present, since it
  cannot be inspected. Verdicts are `Allow`, `Deny` (names what was seen) or `Ask`.
  - PowerShell: `if`/`foreach` conditions and blocks are parsed. Each cmdlet use is recorded as a `CmdletUse` (command,
    `Effect`, target), so a deny reads `Set-Content writes backlog/abc123.toml`. `Copy-Item`/`cp`/`copy` read their
    source and write only their destination. Path-producing stages (`Get-ChildItem`, `Get-Item`, `Resolve-Path`,
    `Select-String`, `Get-FileHash`) piped into a mutator are denied (the entries are what gets changed);
    content-producing stages (`Get-Content`, `cat`, `type`) piped into a writer are allowed when the writer has an
    explicit non-entry target and denied when it has none. Well-known variables (`$env:TEMP`, `$HOME`, ...) resolve.
  - POSIX: `cmd //c|/c|//k|/k ...` is handed to the PowerShell classifier; `patch` is denied when aimed at an entry or run
    inside the backlog directory; `git checkout <rev> -- <entry>` and `git restore --source=<rev>` / `-s <rev> <entry>`
    are denied for any `<rev>` other than `HEAD`, because they overwrite the file from history; `git checkout
    --ours|--theirs`, `git checkout HEAD -- <entry>`, `git restore <path>`, `git restore --staged`, `git add`,
    `git stash` and `git merge` stay allowed (conflict recipes and undoing a hand edit need them).
- **Re-seal asks.** `backlog edit <id> --adopt` and `backlog migrate` are `Ask`: Claude Code prompts the user instead of
  running them; `backlog migrate --dry-run` writes nothing and gets no decision. Nothing else about `backlog ...` is
  treated as a mutation.
- **Not guarded, deliberately.** `.config.toml` (tools may edit the config; a stale config is a `check` finding, not a
  corruption). **Known gaps**, all caught afterwards by `check` or the pre-commit hook: script files, `git apply`,
  `git checkout <rev> <entry>` without `--`, `patch -p1 < x.diff` run from outside the backlog directory, `&` and `&&`
  inside `cmd /c`, pipeline-fed paths in general, paths built dynamically at run time, and a bare-directory write by an
  external program such as `robocopy`. `git commit --no-verify` is not blocked.
- **Post hook state.** A fingerprint of the backlog directory decides whether `check` runs; the session state file
  records the fingerprint and the structured findings (not a hash of the report), and the hook speaks only when the
  set of errors differs from the one it last reported. It lives in `<git common dir>/backlog/hook-state/<session>.json`
  (shared by worktrees, never inside the work tree), falling back to `<temp dir>/backlog-hooks` (the old default) when git
  does not know the directory. Files older than a week are pruned.

## Release and install

Release assets are raw binaries `backlog-<target triple>[.exe]` plus `SHA256SUMS`. `install.sh` (POSIX sh) downloads the
asset for the platform, verifies it, and installs to `~/.local/bin`; `backlog self install [--dir D]` copies the running
binary; `backlog self update` fetches the latest release and replaces the running binary after verifying the checksum.

## Migration from backlog-nu (`backlog migrate`)

One explicit, idempotent conversion; the only code that knows the old format is `src/migrate/legacy.rs`, behind the
default-on cargo feature `legacy-migrate` (it is the only user of the `nuon` and `nu-protocol` crates; building with
`--no-default-features` drops about 2.8 MB from the binary and a large part of the build).

1. Reads `.config.nuon` and every `<id>.nuon` with the real NUON parser (`nuon` 0.116), checks each old entry against
   its old rules and its old seal (the canonical JSON of the old fields, `added` rendered with the entry's own offset),
   converts it to the new typed `Entry`, validates that, and refuses everything (nothing written) when any entry fails.
   Entries that already have a differing `<id>.toml` also refuse.
2. Writes `.config.toml` (tags, `min_version` = this binary, the recorded old `[install]` flags) and the `.toml`
   entries, then deletes the `.nuon` files.
3. Converts legacy flat pin refs (`refs/backlog/<id>`) and recreates missing `refs/backlog/<id>/<commit>` refs.
4. Rewires the repository through the `init` library functions: git hook (old marker replaced, chained hook renamed),
   `.claude/settings.json` (old `nu ... claude.nu` commands dropped, new `backlog hook` commands added), the skill
   (old symlink replaced by the embedded file); a justfile `mod backlog` line is not touched; detection falls back to the artifacts
   when the config carries no install record. `--remove-vendored` deletes the subtree directory (recorded path, or the
   one named by the old `mod backlog` line) after checking it looks like backlog-nu.
5. Prints a note when `.claude/settings.json` permission rules still name `just backlog`; it does not rewrite them.

## Deliberate differences from the Nushell tool

- Wording: messages say `backlog ...` instead of `just backlog ...`; `edit` prints `edited <line>` instead of
  `<id> schema <n>`; `adopt` prints `adopted <id>`; parse errors come from the TOML parser.
- `-r` is JSON; `added` is UTC RFC 3339; location `start`/`end` keys are omitted when null.
- Dates in the text output use the correct UTC offset of each instant. Nushell's `date to-timezone local` applies the
  offset in force today to every date, so entries added in the DST hour after midnight list one day earlier there.
- The list line truncates the first note line at 100 bytes on a character boundary (Nushell cut at a byte and emitted a
  replacement character inside a multi-byte character).
- clap usage errors exit 1 (as every failure did), `-n` rejects negatives at parse time.
- `check` and the staged check read `git ls-files -z`, so unusual file names are not quoted by git.
