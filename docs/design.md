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
- **Raw output is JSON** (`-r`): `list -r`, `search -r`, `show -r`, `check -r` print JSON on stdout. It is the format every
  tool can read (`jq`, `nu from json`, scripts).
- **Seal**: lowercase hex SHA-256 of the compact JSON of the entry without `seal`, fields in a fixed order
  (`schema, id, added, added_at_commit, tags, priority, locations, note, blocked_by, status, resolved,
  resolved_at_commit, resolution`; the last three are skipped while the entry is open), `added` as RFC 3339 UTC. Each
  schema keeps its own formula (schema 1 sealed `area` where schema 2 seals `tags`, and had no status fields). It
  covers values, not file formatting, so reformatting or reordering keys keeps it valid and any value change breaks it.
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
  config edit cannot retroactively fail sealed entries. Tags without globs are never policed.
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
  raised only when something is upgraded. Reads and `check` never run it; pin refs are keyed on id and commit and are not
  touched. It is idempotent, and `--dry-run` takes no locks and writes nothing.
  `migrate` also refreshes the files `init` manages (skill, rule, git hook), for the features recorded `true` in
  `[install]`, from the same planners `init` uses (`src/init/refresh.rs` wraps `skill::plan_file` and `git_hook::plan`;
  there is no second copy of the managed text). A file counts as managed when `init` would overwrite it (the skill and
  rule carry their marker, the hook its marker). The obsolete Justfile module is found by its files rather than the
  record and removed only when its text hashes to one a release installed (`justfile::plan_removal`); anything else is reported
  `left_untouched` and never forced, without a non-zero exit. Data first, then files, written with `init`'s atomic writer;
  `--no-files` skips them. `claude_hook` is left to `init`: it merges into a user-owned JSON file with no managed marker.
  `check` shares the planners and warns (never errors) when a managed file would be updated, and stays silent when the
  feature is off, the file is absent or it is foreign.
- **Pin refs** keep the old naming: `refs/backlog/<id>/<added_at_commit>` points at the commit and keeps it alive.
- **Locks**: `<git common dir>/backlog/locks/<id>.lock` (atomic `mkdir`, pid file, stale detection).
- **Env**: `BACKLOG_PATH` selects the backlog directory; otherwise `backlog/` is searched upward from the cwd for the
  first directory holding `.config.toml`, else `./backlog`.
- **Version gate**: `.config.toml` may hold `min_version`; every command that reads the config refuses with an install
  hint when the running binary is older. The hooks call `backlog` from `PATH`.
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
- **Install record** in `.config.toml` under `[install]` (booleans: `git_hook`, `claude_hook`, `skill`). An obsolete `justfile` key still parses; `migrate` drops it.

## Module layout

`lib` (the module list; `main` is the binary entry), `dir` (paths, env), `config` (typed `.config.toml`), `version`, `error` (oopsie enums; display is a short label, the
reporter prints the cause chain and `help` lines), `entry` (ids, commits, locations), `schema` (`v1` frozen, `v2` latest: entry type, validation, seal, read-verify-upgrade), `vocab` (tag vocabulary, normalisation), `scope` (glob matcher compiled from the vocabulary: inference, `out_of_scope`, `--glob`), `tags` (the `tags` command), `store` (read/write entries,
atomic writes), `git` (tokio subprocess wrapper) + `batch` (persistent `git cat-file --batch` processes behind it), `repo` (git root + backlog dir relative path), `lock`, `conc`
(bounded concurrency), `refs` (pin ref maintenance: gc, repair, unpin), `resolve` (location resolution at a commit),
`check`, `ops` (create, rm), `edit` (edit, adopt), `lifecycle` (resolve, reopen), `deps` (blockers, dependents, cycles), `query` (filters, sort, time parsing, list rendering), `show`, `locate` (`blame`, `hunk`, `range`, `changes` parsers and the pure range resolution),
`guard` + `hook` + `fingerprint` (Claude Code hooks), `init` (repository setup), `selfcmd` (`self install|update`) + `net` (the HTTP client and GitHub release requests it uses),
`migrate` (`backlog migrate`: config chain, entry upgrade; `legacy` and `nuon` behind `legacy-migrate` for NUON repositories), `cli` (clap), `report` (error rendering), `main`.

## Subtle behaviours kept from the Nushell tool

- `check` findings are sorted by level, place, message; exit 1 on any error; the orphan-ref logic (an entry that has
  pin refs but no file is an error only when this branch tracks the file, a warning when another branch or worktree still
  names the refs, i.e. an uncommitted `rm`).
- `rm` keeps a pin ref while another local branch tip or worktree HEAD still names the commit in that entry's file.
- `gc-refs` deletes refs nothing names; `repair-refs` recreates missing refs for entries in the tree or index.
- `list`/`search` skip unreadable files with a stderr notice; `show` and `rm` fail naming the file.
- `list` text: first line of the note, truncated at 100 bytes on a character boundary with an ellipsis.
- `--since`/`--until`: a duration (`7day`, `2wk`) or a date parsed with `dtparse` (the parser Nushell uses for
  `into datetime`); a bare `--until` date means the end of that local day.
- `-n` must be non-negative; clap usage errors exit 1, as every failure of the old tool did.

## Hooks

- git: a POSIX `sh` shim in `<common git dir>/hooks/pre-commit` runs `backlog hook pre-commit <backlog dir>`; it fails
  open (prints one line, exit 0) when `backlog` is not on `PATH`; a foreign hook is chained first.
- Claude Code: `backlog hook pre` (denies edit tools and shell mutations on entry files) and `backlog hook post`
  (advisory check after a change). Both are in `.claude/settings.json`, merged with serde_json.
- the skill is written to `.claude/skills/backlog/SKILL.md` (embedded in the binary).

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
   (old symlink replaced by the embedded file), and removes the `mod backlog` line naming the subtree; detection falls back to the artifacts
   when the config carries no install record. `--remove-vendored` deletes the subtree directory (recorded path, or the
   one named by the old `mod backlog` line) after checking it looks like backlog-nu.
5. Prints a note when `.claude/settings.json` permission rules still name `just backlog`; it does not rewrite them.

## Deliberate differences from the Nushell tool

- Wording: messages say `backlog ...` instead of `just backlog ...`; `edit` prints `edited <id>` instead of
  `<id> schema <n>`; `adopt` prints `adopted <id>`; parse errors come from the TOML parser.
- `-r` is JSON; `added` is UTC RFC 3339; location `start`/`end` keys are omitted when null.
- Dates in the text output use the correct UTC offset of each instant. Nushell's `date to-timezone local` applies the
  offset in force today to every date, so entries added in the DST hour after midnight list one day earlier there.
- The list line truncates the first note line at 100 bytes on a character boundary (Nushell cut at a byte and emitted a
  replacement character inside a multi-byte character).
- clap usage errors exit 1 (as every failure did), `-n` rejects negatives at parse time.
- `check` and the staged check read `git ls-files -z`, so unusual file names are not quoted by git.
