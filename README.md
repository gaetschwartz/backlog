# backlog

A project backlog stored as one sealed [TOML](https://toml.io) file per entry, managed by a single native binary. Every
entry cites code locations and pins the commit it was written against, so the cited lines can still be shown after the
code has moved. Every entry carries a content seal, so a file that was changed by hand is caught by `check`.

`backlog` replaces the Nushell tool `backlog-nu` (same commands and ideas, one binary, a new on-disk format and one
explicit migration). It needs `git` at run time and nothing else.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh
backlog init            # inside a git repository
```

`install.sh` downloads the binary for your platform from the latest GitHub release, verifies it against the release's
`SHA256SUMS`, and installs it to `~/.local/bin` (no root, no sudo). See "Installation" for the options.

## Usage

```
backlog create [--tags ingest] [--no-infer] --priority 2 "note text" crates/mail/src/idle.rs:123-321 README.md
backlog edit ID [--tags A,B] [--priority N] [--note TEXT] [--blocked-by IDS] [LOCATION...]
backlog edit ID --adopt
backlog list [-n N] [-s FIELDS] [--priority 1,2] [--tag a,b] [--commit SHA] [--since D] [--until D] [--path TEXT]
             [--glob PATTERN,...] [--resolved | --all | --ready | --blocked] [-r]
backlog search QUERY [--regex] [same flags as list]
backlog show ID [-A N] [-B N] [-C N] [--now] [-r]
backlog locate ID... [-r]
backlog resolve ID... [--note TEXT]
backlog reopen ID...
backlog rm ID...
backlog tags [-r]
backlog tags --of PATH... [-r]
backlog check [--staged] [-r]
backlog gc-refs [--dry]
backlog repair-refs [--dry]
backlog init [flags]
backlog self install [--dir DIR] [--force]
backlog self update [--check] [--version X.Y.Z]
backlog migrate [--dry-run] [-r] [--no-files] [--remove-vendored]
```

A note or query that starts with a dash goes after a double dash: `backlog create --tags ui --priority 2 -- "- note" README.md`.

- **Locations** are `path[:start[-end]]`, relative to the repository root. The line spec is read from the text after the
  last colon, and only when it is `digits` or `digits-digits`; otherwise the whole argument is the path. `create` refuses a
  path that is missing at `HEAD`, a range beyond the end of the file at `HEAD`, and line numbers on a file with
  uncommitted changes (the bare path is allowed).
- **`edit`** changes the given fields. `--blocked-by ""` clears the list. Locations given as arguments replace the whole
  list; they are validated like `create` and re-pin the entry to `HEAD` (`added_at_commit` becomes `HEAD` and a pin ref
  for it is added beside the existing ones; `added` stays). Every edit re-validates and re-seals, and writes nothing when
  validation fails.
- **`edit --adopt`** is the only way to accept a file edited by hand. It is exclusive with every other option, reads the
  file as it is on disk, runs the full validation (id equals file name, tags within the configured vocabulary, locations resolve at the
  pinned commit when that commit exists, `added_at_commit` is one of the id's pinned commits when the id has any pin ref),
  and only then re-seals and rewrites the file in canonical formatting. On failure it prints every error and leaves the
  file untouched. Agents must never run it unless the user asks.
- **`list` and `search`** sort on a comma-separated field list (`priority`, `added`, `id`; default
  `priority,added`). A `-` prefix reverses a field: `--sort=-added`. `id` is always the final key, so the order is total. `--since` and `--until` take a date, a datetime or a duration (`7day`, `2wk`). A
  bare date (`2026-10-05`) means the whole local day: `--since` starts at 00:00 and `--until` ends at 23:59:59.
  `--tag a,b` keeps entries carrying any of the tags, and `search` also matches tags. `--path` is a substring of a location path (entries without locations never match); `--glob PATTERN[,PATTERN...]` (repeatable) keeps entries with a location matching any glob (`*` stays inside a directory, `**` crosses; a directory location such as `crates/mail` matches `crates/mail/**`), combined with the other filters; `--commit` is a prefix of
  `added_at_commit`. Times display in local time.
- **Open and resolved.** `list` and `search` show open entries only. `--resolved` shows only resolved entries and `--all`
  both (resolved lines end with `[resolved DATE]`). `--ready` keeps open entries with no open blocker, `--blocked` open
  entries with at least one blocker that is open or missing (a dangling id also stays a `check` error). A resolved blocker
  does not block. `--ready` and `--blocked` only make sense for open entries, so they conflict with each other and with
  `--resolved` and `--all`, as do `--resolved` and `--all`; clap reports a usage error. Both combine with every other filter.
- **`resolve`** marks entries resolved: it sets `status = "resolved"`, `resolved` (now), `resolved_at_commit` (`HEAD`) and,
  with `--note`, `resolution`, then re-seals and rewrites the file on the latest schema under the per-entry lock. Pin refs
  are kept. Several ids are processed in turn and each outcome is printed (`resolved <id>`, `<id> is already resolved` for a
  no-op that rewrites nothing, or an error on stderr); the exit status is non-zero if any id failed, and the others are
  still applied. An entry that is invalid under the current config (a tag outside the vocabulary, too few tags) is refused with
  its problems instead of being sealed as is; fix it with `backlog edit`. **`reopen`** clears the resolution and sets the entry back to open. **`rm`** is for entries recorded by
  mistake: it warns on stderr when other entries still list the removed id in `blocked_by` (they then show a dangling
  blocker error in `check`) and removes it anyway.
- **Dependencies.** `blocked_by` is stored; the reverse is not. `show` prints `blocks: x, y` by scanning every entry
  (`show -r` has a `blocks` array), `edit --blocked-by` (and `edit --adopt`) refuses a change that closes a `blocked_by` cycle, and `check` reports any cycle as an error naming its ids in order
  (`a -> b -> a`), once per cycle.
- **`-r` / `--raw`** prints the filtered, sorted and limited records (or the check findings) as JSON on stdout, nothing on
  stderr: `backlog list -r | jq '.[] | select(.priority == 1)'`.
- **`show`** prints each location with line numbers, the cited lines marked `>`, and `-A`/`-B`/`-C` lines of context
  (default 3 each, clamped to the file), read from the pinned commit. It reports how many commits the pin is behind
  `HEAD` and whether each file changed since. `show -r` prints the record with expanded `lines` (`n`, `text`, `cited`)
  and the `ref` that was used. A resolved entry also prints `resolved:` and `resolution:` lines (`resolved`,
  `resolved_at_commit`, `resolution` in the JSON), and every entry its `blocks:` line.

### locate

`backlog locate ID... [-r]` translates every location of an entry from its pinned commit to `HEAD`, because the line numbers
in an old entry drift as the code moves. `show ID --now` appends the same translation to the normal `show` output (`-r`
adds a `now` array). `list` and `search` never run it: it starts git processes per file.

Each location gets one status:

- `unchanged`: the lines survive untouched. The new path and range are printed, with `(moved)` when the path changed.
- `modified`: the lines were edited since. The nearest surviving range is printed and the entry may be stale: a range whose
  middle was edited keeps its span, a range with a deleted end shrinks to the surviving lines, and an edited line is reported at
  the place between its unchanged neighbours.
- `deleted`: the lines are gone; the commit that removed them is named.
- `file-deleted`: the file is gone or moved out; the commit that removed it is named (the first deletion after the pinned
  commit), and the destination when some of its lines survive elsewhere.
- `error`: this one location cannot be translated (its path is missing at the pinned commit, its range is past the end of
  the file, git failed). The reason is printed, the other locations still print, and the exit status is 1.

A location without a line range (a whole file or a directory) is translated by path only, following git's rename detection.

```
$ backlog locate a1b2c3
a1b2c3  src/a.rs:25  unchanged -> src/b.rs:26 (moved)
a1b2c3  src/a.rs:30  modified -> src/b.rs:31 (edited in 0f3e9d2a; the entry may be stale)
a1b2c3  src/a.rs:20  deleted by 7c41be09
a1b2c3  src/gone.rs:3  error: src/gone.rs does not exist at its pinned commit 4747cce6
```

`-r` prints an array with one object per entry (`id`, `pinned`, `head`, `locations`); each location has `index`, `old`
(`path`, `start`, `end`), `status` (`unchanged`, `modified`, `deleted`, `file-deleted`, `error`), `new` (same shape, when any),
`commit` (when any), `message` (the reason, for `error` only) and `approximate`. When the pinned commit is not an ancestor of `HEAD` (rewritten history) the
translation falls back to a tree diff, every result has `approximate: true`, and no line-removing commit is named. An entry
whose pinned commit is missing from the clone is an error naming the id. Resolved entries can be located too.

### check

`check` exits non-zero on any error and validates:

- the config (`.config.toml`, required, not sealed) and every entry;
- the seal of every entry;
- file name against id, id uniqueness, `blocked_by` targets (unknown ids, and cycles with the ids in order), tags (charset, configured vocabulary, `tags_required`);
- a warning, never an error, for every tag with globs that none of the entry's locations match, unless its `out_of_scope` is `allow`;
- a warning, never an error, for every entry still on an older schema (`N entries on schema 1, run `backlog migrate``) and for an older config;
- a warning, never an error, for an installed skill, rule or git hook that backlog manages but whose text differs from this binary's (`skill: .claude/skills/backlog/SKILL.md is out of date, run `backlog migrate``). It is silent when the feature is off in `[install]`, when the file is absent, and when the file is not backlog's own;
- a warning, never an error, for the obsolete Justfile module that older releases installed (`justfile: backlog/backlog.Justfile is obsolete, run `backlog migrate` to remove it`);
- that the backlog directory holds only `<id>.toml` files and `.config.toml`: any other `*.toml` file (a hidden file, a
  name that is not an id) is an error naming the file, and a symlinked entry is an error;
- the pin ref `refs/backlog/<id>/<added_at_commit>`: an absent ref is only a warning (fresh clones and CI have none), and
  further refs for the same id are normal (other branches carry files that name other commits). When the pinned commit is
  reachable from a local branch, the warning ends with the fix, `backlog repair-refs`, and the equivalent `git update-ref` command;
- that no legacy pin ref `refs/backlog/<id>` is left: each one is an error that says to run `backlog migrate`;
- every location at the pinned commit: an error when the commit exists and the path or range does not resolve, a warning
  when the commit object is absent.

**Orphan refs.** `refs/backlog/*` is shared by every worktree of a repository, so an id that has pin refs but no entry file
in the current checkout is an error only when `<backlog dir>/<id>.toml` is tracked at `HEAD` or present in the index (the file
existed on this branch and was deleted or is missing; the message says to `git restore` it). Refs of an entry that
this branch never had belong to another branch or worktree and are ignored.

The exception is the state `rm` leaves behind: when every remaining ref of the id is still named by another local branch
tip or another worktree's HEAD (the very condition under which `rm` keeps a ref), the missing file is a deliberate,
not yet committed deletion. `check` and `check --staged` then report a warning that says to commit the deletion, not an
error, so the removal can be committed. A missing file whose refs nothing else names stays an error.

`check --staged` validates the version of each entry in the git index instead of the working tree. It fails on a staged
deletion of an entry whose pin refs still exist and that no other branch or worktree names (restore it with
`git restore --staged --worktree <file>`, or delete the entry with `backlog rm`), and on a staged stray or symlinked
file. In this mode only a staged deletion makes a ref an orphan.

`list`, `search` and `create` skip files that are not usable entries and say so on stderr (`skipped N file(s) ...`);
`show` and `rm` fail with a message naming the file. `check` is where such files are reported as errors.

## Storage

The backlog directory holds `<id>.toml` per entry and `.config.toml`.

`.config.toml` (not sealed; comments are kept when `backlog init` updates it):

```toml
schema = 2
min_version = "0.2.1"
tags_required = 1
tags = [
    "ingest",
    "ui",
]

[install]
git_hook = true
claude_hook = true
skill = true
```

`out_of_scope` (below) is optional and `backlog init` does not write it.

`min_version` is the version gate: every command that reads the config refuses to run when the binary is older, and says
to run `backlog self update`. `[install]` records what `backlog init` set up, and becomes its defaults on the next run.

### Tags

An entry carries zero or more `tags`: lowercase, `[a-z0-9][a-z0-9_-]*`, deduplicated and sorted when written.
`.config.toml` decides which are allowed. A missing `tags` key means free tags (any valid name). A present `tags` is a
closed set, in one of three shapes:

```toml
tags = ["bug", "perf"]            # list: names only

[tags]                            # table: names with descriptions
bug = "Behaviour that contradicts the documented intent"

[tags.ingest]                     # table value: description, globs, per-tag out_of_scope
description = "IMAP/IDLE intake"
globs = ["crates/mail/**"]
out_of_scope = "deny"
```

`tags_required` (default 0) is the minimum number of tags per entry; `create --tags a,b` and `edit --tags a,b` (which
replaces the whole set) refuse names outside a closed set. `backlog tags` prints the vocabulary with its globs and the
effective scope policy of each tag (`-r` as JSON). A schema 1 config with `areas = [...]` is read as a
closed `tags` set with `tags_required = 1`.

**Globs and inference.** `globs` are matched with the `globset` parser against the repo-relative location paths, with `*`
confined to one directory and `**` crossing directories. A location without a line range that names a directory
(`crates/mail`) matches `crates/mail/**`. `create` adds, to the explicit `--tags`, every tag whose globs match any
location (the union, never an ambiguity error) and prints `tags: a, b (inferred: b)` on stderr; `--no-infer` turns that
off. If fewer than `tags_required` tags remain, `create` fails and lists the closed vocabulary. A free vocabulary has no
globs, so nothing is inferred there. `edit` never infers. `backlog tags --of PATH...` prints which tags match each path
and the union `create` would infer.

**`out_of_scope`** (`allow`, `warn` default, `deny`; global key, overridable per tag) decides what happens when an entry
carries a tag with globs but none of its locations match them: `allow` is silent, `warn` prints a warning on stderr from
`create` and `edit`, and `deny` makes them refuse, naming the tag, its globs and the locations. `edit` checks the final
entry whenever it changes tags or locations. `check` reports `warn` and `deny` violations as warnings only, never
errors, so changing a glob cannot make sealed entries fail. Tags without globs are never checked.

### Entry (schema 2)

```toml
schema = 2
id = "a1b2c3"
added = "2026-10-08T08:00:00Z"
added_at_commit = "<full sha of HEAD at creation>"
tags = ["ingest"]
priority = 2
note = "..."
blocked_by = []
status = "open"
seal = "<64 hex digits>"

[[locations]]
path = "crates/mail/src/idle.rs"
start = 123
end = 321

[[locations]]
path = "README.md"
```

A resolved entry has `status = "resolved"` and, before `seal`, `resolved` (RFC 3339 UTC), `resolved_at_commit` and, when
`resolve --note` was given, `resolution`.

`id` is six lowercase hex digits for new entries and equals the file stem. Migrated ids may also use other letters,
digits, `_` and `-`; every id matches `^[A-Za-z0-9_][A-Za-z0-9_-]*$`, so an id can never name a path outside the backlog
directory or a hidden file. `priority` is an integer from 1 (highest) to 5. `create` and an `edit` that passes locations
require at least one location; `end` needs `start`, and `start <= end`. Entries migrated from the oldest Nushell schema may
have no locations (`show` flags them). Unknown fields are rejected, inside locations too. `added` is RFC 3339 UTC.

### Schemas

Entries and the config carry a schema (`schema` in the entry, `schema` in `.config.toml`, missing = 1). Schema 2 replaced
the single `area` by `tags` and added `status`. Any version can be read: the file is parsed with the frozen definition of
its own schema, its seal is verified with that schema's formula, and it is upgraded in memory. Reads (`list`, `show`,
`search`, `check`) never write. A change to an entry (`create`, `edit`, `edit --adopt`) rewrites that one file on the
latest schema with a new seal, so a directory can hold several schemas at once. An entry on a schema newer than the
binary is refused with a hint to run `backlog self update`.

### The seal

`seal` is the lowercase hex SHA-256 of the compact JSON of the entry without `seal`: fields in a fixed order
(`schema, id, added, added_at_commit, tags, priority, locations, note, blocked_by, status, resolved, resolved_at_commit, resolution`; the last three are omitted while the entry is open). Entries on an older schema keep the seal formula of their own schema, which is verified before the entry is upgraded in memory. It covers values, not file
formatting, so reformatting or reordering keys keeps it valid, and any value change breaks it. Entries are changed only
through `backlog create|edit|resolve|reopen|rm`. A hand edit is re-accepted only through `backlog edit <id> --adopt`, which the user
runs. **Agents must never read, copy or recompute a seal, and never run `--adopt` unless the user asks.**

`--adopt` cannot change what the repository vouches for. When the entry is tracked at `HEAD` it cannot change `added`;
`added_at_commit` must be one of the id's pinned commits when the id has any pin ref, else equal the tracked value. With
neither available (a fresh clone, an untracked entry) it is allowed and prints a warning.

### Pinned commits

Every pinned commit has its own ref, `refs/backlog/<id>/<added_at_commit>`, whose value is that commit; it keeps the commit
alive through amends, rebases and `git gc`. The refs are shared by every worktree of the repository while the entry files
belong to a branch, so an id can have several refs, one per commit that some branch's file names.

- `create` pins `HEAD`.
- `edit` with locations adds the ref for the new `HEAD` and leaves the existing refs of the id alone; when the commit does
  not change it adds nothing.
- `rm` deletes the file and, of the id's refs, only those that no other branch or worktree still names: a ref survives
  while some other local branch tip, or the HEAD of another worktree (a detached one included), has
  `<backlog dir>/<id>.toml` naming that commit. The current checkout does not count, since it stops tracking the file once
  the removal is committed. It prints `removed <id>` per entry and, when refs were kept, which ones and why; commit the
  deletion, and `gc-refs` drops the refs once nothing names them.
- `resolve` and `reopen` leave the refs alone: a resolved entry keeps its pin.
- `show` reads from `refs/backlog/<id>/<added_at_commit>`, else `added_at_commit`, else `HEAD` with a prominent notice.
- A new id is never one that has any ref.

The refs live in the local repository: push them (`git push origin 'refs/backlog/*'`) if other clones need them.

### Collecting and recreating refs

```sh
backlog gc-refs [--dry]
backlog repair-refs [--dry]
```

`gc-refs` deletes every `refs/backlog/<id>/<commit>` for which no local branch tip, no worktree HEAD, and neither the
index nor the working tree of the current checkout has `<backlog dir>/<id>.toml` naming `<commit>`. `--dry` deletes
nothing and lists what it would delete. It never runs on its own. Uncommitted files in other worktrees are not seen: run
it where nothing of the kind is pending, or use `--dry` first.

`repair-refs` is the additive counterpart: for every entry file in the working tree or index of the current checkout, it
creates `refs/backlog/<id>/<added_at_commit>` when it is missing. A commit that is not a full object id present in this
clone cannot be pinned: that entry is reported as unrepairable and nothing is created for it. It prints each created ref
and a summary (`created`, `already fine`, `unrepairable`), is idempotent, never deletes a ref and never rewrites an
entry. `--dry` creates nothing.

### Writes and locks

An entry file is written to a hidden temporary file beside it and renamed over the original, so a crash never leaves a
truncated entry. `create`, `edit`, `edit --adopt`, `resolve`, `reopen` and `rm` hold a per-entry lock for the whole read-modify-write: an
atomic `mkdir` of `<git common dir>/backlog/locks/<id>.lock` (outside the backlog directory, shared by all worktrees),
taken before the entry is read. A second command waits briefly and then fails with a message naming the holder. A lock
whose process is gone, or that is stale, is broken.

## Environment

| Variable | Meaning |
|---|---|
| `BACKLOG_PATH` | The backlog directory. Empty counts as unset. A relative value is resolved against the current directory. |

Without `BACKLOG_PATH`, `backlog/` is searched upward from the current directory for the first one holding
`.config.toml`; when there is none the directory is `./backlog`. Git commands always run in the repository that contains
the backlog directory, so location paths mean the same thing wherever you invoke from.

The release repository and API that `backlog self update` talks to can be overridden with `BACKLOG_RELEASE_REPO`
(default `gaetschwartz/backlog`) and `BACKLOG_API_BASE` (default `https://api.github.com`). `NO_COLOR` turns colour off.

## Installation

### The release assets

Every release (a `v*` tag) carries raw binaries named `backlog-<target triple>` (`.exe` on Windows) and one `SHA256SUMS`
file in `sha256sum` format (`<hash>  <file>`):

| Asset | Platform |
|---|---|
| `backlog-x86_64-unknown-linux-gnu` | Linux x86-64, glibc (built on Ubuntu 22.04: glibc 2.35 or later) |
| `backlog-aarch64-unknown-linux-gnu` | Linux ARM64, glibc |
| `backlog-x86_64-unknown-linux-musl` | Linux x86-64, static (Alpine, any glibc) |
| `backlog-aarch64-unknown-linux-musl` | Linux ARM64, static |
| `backlog-x86_64-apple-darwin` | macOS Intel |
| `backlog-aarch64-apple-darwin` | macOS Apple Silicon |
| `backlog-x86_64-pc-windows-msvc.exe` | Windows x86-64 |

To verify by hand: `sha256sum -c --ignore-missing SHA256SUMS`.

### install.sh

```sh
curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh
curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh -s -- --dir ~/bin --version 0.2.1
```

POSIX `sh`. It detects the operating system, the architecture (an x86-64 shell under Rosetta installs the ARM64
build) and, on Linux, glibc against musl; downloads `backlog-<triple>` and `SHA256SUMS` with `curl` (or `wget`);
refuses to install when the SHA-256 (`sha256sum`, else `shasum -a 256`) does not match; installs to
`${BACKLOG_INSTALL_DIR:-$HOME/.local/bin}`; and prints the `PATH` line for your shell when the directory is not on
`PATH`. Flags: `--dir DIR`, `--version X.Y.Z` (or `BACKLOG_VERSION`), `--help`. Colour only on a terminal and with
`NO_COLOR` unset. It never uses sudo.

### backlog self install

`backlog self install [--dir DIR]` copies the running executable into `DIR` (default `~/.local/bin`, or
`%LOCALAPPDATA%\Programs\backlog\bin` on Windows), atomically, and prints the `PATH` line for your shell (`export` for
bash, zsh and sh, `fish_add_path` for fish, `setx` on Windows) when `DIR` is not on `PATH`. It leaves a different
binary already there alone unless `--force`.

### backlog self update

`backlog self update` asks the GitHub releases API for the newest release (or `--version X.Y.Z`), picks the asset for the
platform the binary was built for (musl stays musl), downloads it and `SHA256SUMS`, refuses when the checksum does not
match, and replaces the running executable (a rename over it on Unix; on Windows the running file is renamed aside
first). `--check` only reports. It never needs root; when the executable's directory is not writable it says so and
suggests `backlog self install --dir`.

### backlog init

Run it inside a git repository to set it up for `backlog`:

```sh
backlog init
```

It asks, with the default shown: the backlog directory (`backlog`), the tags (a comma list, empty for free tags) and the minimum tags per entry (`0`, or `1` with a list), only when
`.config.toml` does not exist yet, and whether to install the git pre-commit hook, the Claude Code hooks and the Claude
Code skill with its rule (all yes). Before it writes anything it prints the plan, naming every file it will
create or change, and asks for confirmation. It then writes:

- `<backlog dir>/.config.toml` (only when absent: `schema`, `tags`, `tags_required` and `min_version`, the running version) and always the
  `[install]` record of the answers;
- `<git common dir>/hooks/pre-commit`, the shim described under "Git pre-commit hook";
- the hooks in `.claude/settings.json`, merged with the existing JSON: other keys and other hooks are never touched, a key
  keeps its position, and our two entries are added only when absent;
- `.claude/skills/backlog/SKILL.md`, the skill embedded in the binary, and `.claude/rules/backlog.md`, the short rule
  Claude Code loads in every session;
- the removal of the Justfile module older releases installed (`<backlog dir>/backlog.Justfile` and its
  `mod backlog` line in the root justfile), as `migrate` does below.

Running it again changes nothing and says `already up to date` per item; the recorded answers are its defaults. Flags:

| Flag | Meaning |
|---|---|
| `--yes`, `-y` | take the default (or the recorded answer) for every question and skip the confirmation; without a terminal and without `--yes` it fails instead of waiting |
| `--dry-run` | print the plan and change nothing |
| `--tags a,b` | the closed tag set of a new backlog (omitted: any tag is accepted) |
| `--tags-required N` | the minimum number of tags per entry of a new backlog |
| `--dir PATH` | the backlog directory (relative to the current directory) |
| `--no-git-hook`, `--no-claude-hook`, `--no-skill` | leave that feature out (the positive forms `--git-hook`, ... answer yes without asking) |
| `--force-skill` | overwrite a `SKILL.md` or rule file that backlog does not manage |

It refuses, and writes nothing at all, when it would have to write through a symlinked hook, chain over an existing
`pre-commit.before-backlog`, parse a `settings.json` that is not a JSON object, or overwrite a skill file it does not
manage. Commit the result.

## Hooks

### Git pre-commit hook

`backlog init` writes `<git common dir>/hooks/pre-commit`, shared by all worktrees. It is a POSIX `sh` shim of about
a dozen lines (`hooks/pre-commit-shim.sh` in this repository, embedded in the binary) and is `sh` on purpose: git runs
hooks with whatever `PATH` the committing tool has, and a hook that fails when `backlog` is not installed would fail
every commit. The shim unsets `GIT_DIR`/`GIT_WORK_TREE`, runs a preserved foreign hook first, prints one line and exits 0
(fails open) when `backlog` is not on `PATH`, and otherwise runs `backlog hook pre-commit <backlog dir>`. That runs
`check --staged`, and only when the staged changes touch the backlog directory. When it rejects the commit it prints the
findings and how to recover: `git restore --staged --worktree <file>` for a wrong deletion or a hand edit,
`git restore --staged <backlog dir>` to unstage everything, and `backlog check --staged` to repeat the check. It also
applies the `min_version` gate.

An existing foreign pre-commit hook is moved to `pre-commit.before-backlog` and runs first; the installer refuses to chain
when that name is taken, and refuses to write through a symlinked hook. Re-running it replaces its own hook only (found
by the marker line `# backlog managed pre-commit hook`).

### Claude Code hooks

`backlog init` merges this into `.claude/settings.json` (the commands are wrappers that print one line and exit 0 when
`backlog` is not installed):

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write|MultiEdit|NotebookEdit|mcp__plugin_serena_serena__.*|Bash",
        "hooks": [{"type": "command", "command": "command -v backlog >/dev/null 2>&1 || { echo \"backlog: not installed; the backlog hook is skipped (install: https://github.com/gaetschwartz/backlog#install)\" >&2; exit 0; }; exec backlog hook pre"}]
      }
    ],
    "PostToolUse": [
      {
        "matcher": ".*",
        "hooks": [{"type": "command", "command": "command -v backlog >/dev/null 2>&1 || { echo \"backlog: not installed; the backlog hook is skipped (install: https://github.com/gaetschwartz/backlog#install)\" >&2; exit 0; }; exec backlog hook post"}]
      }
    ]
  }
}
```

- **PreToolUse** (`backlog hook pre`) denies the edit tools (`Edit`, `Write`, `MultiEdit`, `NotebookEdit`) and the Serena
  write tools when the resolved path is an entry file (`<backlog dir>/<id>.toml`; `.config.toml` and everything else stay
  allowed), and classifies Bash (and Serena's `execute_shell_command`) commands that would delete, move, overwrite or
  redirect into an entry file. It is a best-effort token scan: scripts that live in another file, command substitution and
  computed paths pass it, and `check` still catches the result. `backlog <command>` itself is never seen as a mutation.
- **PostToolUse** (`backlog hook post`) fingerprints the backlog directory and, only when it changed, runs `check`. **It
  never blocks**: it always exits 0, and findings are advisory context that says no tool call failed because of them and
  gives the fix. Only errors are reported, never warnings, and an unchanged problem is reported once per session.
- An internal failure exits 1, which Claude Code treats as non-blocking.

What each hook gates: PreToolUse denies the edit tools and shell mutations on entry files, and nothing else; PostToolUse
gates nothing; the git pre-commit hook rejects a commit whose staged backlog changes fail `check --staged`.

### Claude Code skill

`.claude/skills/backlog/SKILL.md` teaches an agent when to use the backlog, the `backlog` commands, which entries it may
add on its own (found defects) and which need the user's yes (ideas, features), running `backlog tags` before `create`,
resolving an entry the moment it is done (`rm` is for mistakes), never editing a sealed file, recomputing a seal or
running `--adopt` or `migrate` unasked, and how to recover from each `check` finding. It is embedded in
the binary and carries a `<!-- managed by backlog init -->` marker: `backlog init` overwrites it when it carries the marker
(so a new release updates it) and refuses to touch a file that does not.

A skill loads only when the agent judges it relevant, which misses the moment that matters most: a defect noticed in
passing during unrelated work. `.claude/rules/backlog.md`, installed with the skill and managed the same way, is the
always-loaded half: a few lines saying to record every found issue at once, ask before recording ideas, search before
touching code, resolve when done, never edit entry files, and how to mention an entry (`` `<id>` (P<priority>) summary ``).
It points at the skill for everything else.

### CI check

```yaml
  backlog:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - run: curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh
      - run: ~/.local/bin/backlog check
```

Pin refs are absent in a fresh clone, so `check` reports warnings there; with the full history it still verifies every
location at the recorded commit.

## Upgrading the schema (`backlog migrate`)

Entries and the config carry a `schema`. A newer binary reads older schemas in memory and never rewrites them on a read;
`backlog check` only warns (`N entries on schema 1, run `backlog migrate``). `backlog migrate` brings everything to the
latest schema in one run, and it is run by the user: agents never run it unprompted and never recompute a seal by hand.

```sh
backlog migrate --dry-run   # print the plan, write nothing
backlog migrate
git add -A && git commit
```

It prints a plan first (config changes, entries to upgrade, already current, skipped), then applies it:

- the config is rewritten with `toml_edit`, so comments and the `[install]` table survive: `areas` becomes `tags`,
  `tags_required = 1` is set, `schema = 2` is added, and `min_version` is raised to the running binary;
- every entry on an older schema is rewritten, one file at a time under its lock, as the latest schema with a new seal.
  The old seal is verified with the old schema's own formula first. An entry whose seal does not verify, a file that does
  not parse, a symlink, and an entry whose upgrade would be invalid (an `area` that is not a valid tag, such as `core ui`,
  or empty while `tags_required` asks for one, or missing from the closed vocabulary of the config being written) are
  skipped with the reason, left byte for byte as they were, and make the exit status non-zero; the user reviews the
  file and decides (`backlog edit <id>` to fix it, `backlog edit <id> --adopt` after a hand edit);
- an entry on a schema newer than the binary stops the whole run before anything is written (`backlog self update`);
- pin refs are keyed on the id and the commit, not on tags, so they are not touched (only legacy flat refs
  `refs/backlog/<id>` are converted);
- a second run changes nothing and says so. `-r` prints the plan and the result as JSON.

It also refreshes the files `backlog init` manages, so an update of the binary needs no separate `init`. Only the features
recorded `true` in the config's `[install]` table are considered, and only files that are backlog's own: the skill
(`.claude/skills/backlog/SKILL.md` and `.claude/rules/backlog.md`, recognised by their `managed by backlog init`
marker) and the git `pre-commit` hook (recognised by its marker). Whatever `[install]` says, it removes the obsolete
Justfile module (`backlog.Justfile` next to the entries, and its `mod backlog` line; a root justfile left empty is
deleted) when the module's text is one a backlog release installed, reports a hand-edited one as `left untouched`, and
drops the `justfile` key from `[install]`. `migrate` never forces: a skill or hook that is not backlog's is reported as `left untouched`, with the hint
(`backlog init --force-skill` for the skill), and this alone does not make the exit status non-zero. A file that is missing
for a feature recorded `true` is created, as `init` would. The plan lists each file next to the config and the entries
(`skill: update .claude/skills/backlog/SKILL.md`, `justfile: remove backlog/backlog.Justfile ...`), `-r` adds a
`files` array with `feature`, `status` (`up_to_date`, `update`, `left_untouched`, `create`, `remove`), `path` and an
optional `note`, and `--dry-run`
writes none of it. The data is migrated first, then the files; skipped entries do not stop the files, but the exit status
stays non-zero for them. `--no-files` restricts the run to the schema. The Claude Code hooks in `.claude/settings.json`
are not part of this: they are merged into a JSON file the user owns, so they stay with `backlog init`.

`migrate` works with or without the `legacy-migrate` cargo feature; the feature only adds the NUON step described next.

## Migrating from backlog-nu

A repository that vendored the Nushell tool (a `git subtree` such as `tools/backlog-nu`, NUON entries in
`backlog/*.nuon`) is converted by one command, run once in the repository:

```sh
backlog migrate            # add --dry-run to see the plan first
backlog migrate --remove-vendored
git add -A && git commit
```

It converts the entries, the config and the pin refs in place, and rewires the hooks, the skill link and the justfile
line to the new model: the git hook becomes the `backlog` shim (the old chained hook name is carried over), the old
`nu ... claude.nu` entries in `.claude/settings.json` are replaced by the `backlog hook` commands, the
`.claude/skills/backlog` symlink into the subtree becomes a directory with the embedded skill, and the
`mod backlog` line that pointed into the subtree is removed. Entries are validated and their seals recomputed; it is
idempotent, and it refuses to touch anything it cannot validate (the repository is left as it was). `--remove-vendored`
also deletes the old subtree directory. The converted entries are written on the latest schema, and the general schema
upgrade above then runs in the same invocation, so a NUON repository ends on the latest schema in one run. Then commit.

### What changed from backlog-nu

- A binary instead of Nushell scripts plus `just`: `backlog list` instead of `just backlog list`. `nu` and `just` are not
  needed.
- Entries are `<id>.toml`, the config is `.config.toml` (comments survive), time is RFC 3339 UTC, and `-r` prints JSON
  instead of NUON. The seal is the SHA-256 of canonical JSON, as before, over the same fields.
- Entries carry a `schema` (now 2, with `tags`); `migrate` maps both old Nushell schemas, and any older Rust schema, onto the latest.
- `update`, `install-hooks`, `install-skill` and `migrate-refs` are gone: `backlog self update` updates the binary,
  `backlog init` installs the hooks and the skill (and refreshes them after an update), and `backlog migrate` does the
  one-time conversion, including the legacy pin refs.
- `.config.toml` can set `min_version`; an older binary refuses to run and says to `backlog self update`.
- `BACKLOG_PATH` is the only environment variable (it replaces `BACKLOG_NU_PATH`); the hooks call `backlog` from `PATH`
  and fail open when it is missing.
- Nothing is vendored into the repository any more: no subtree, no `tools/backlog-nu`.

## Parity with backlog-nu

The Rust tool was checked against the Nushell tool on a migrated clone of a real repository (196 entries, 103 legacy and
93 current): the same commands run on the original with the Nushell baseline and on the `backlog migrate`d copy with
this binary, comparing parsed outputs, rendered text, exit codes and git refs. 515 cases, all equivalent:

| Command | Cases | Result |
|---|---|---|
| `list` (every filter, sort, limit, `-r`, errors) | 78 | identical order, fields, text |
| `search` (plain, `--regex`, filters, invalid regex) | 31 | identical |
| `show` (context flags, `-r`, legacy entry, errors) | 23 | identical |
| `check` clean, `-r`, `--staged` | 3 | identical |
| `check` with injected defects (tampered seal, missing pin ref, bad location, range past EOF, directory with lines, unknown commit, unknown tag/blocker, self blocker, bad priority, duplicate id, stray, symlink, unparseable file, deleted tracked entry, staged deletion, missing/empty config, renamed file, no repository, legacy flat ref; each case checked as `-r` findings and as text/exit code) | 60 | same findings, level and place; messages equal except parse-error wording |
| `create` (all fields, multi-line/unicode notes, dash note, every refusal) | 37 | identical entries and refs, same exit codes |
| `edit` (every field, repin, legacy entry, refusals, `--adopt` and its identity checks) | 44 | identical results |
| `rm` (one, many, unknown, refs kept by another branch), `gc-refs`, `repair-refs`, legacy flat refs | 23 | identical |
| Claude guard `pre` (shell, edit tools, Serena, `replace_in_files` scopes) | 208 | identical decisions |
| Claude `post` (once-only advice, session state) and git pre-commit hook | 4 | identical |
| `BACKLOG_PATH`, upward discovery | 4 | identical |

Deliberate differences: messages say `backlog` instead of `just backlog`; `edit` prints `edited <id>`; `-r` is JSON;
the dates in `list`/`show` use each instant's real UTC offset (Nushell applies today's offset, so 23 of the 196 entries
list one day earlier there); a note is truncated at a character boundary. See `docs/design.md`.

Wall time on the 196 entries (median of several runs, release build): `list` 0.41 s (Nushell) vs 0.014 s; `check`
2.7 s vs 0.15 s; `search` 0.29 s vs 0.012 s.

## Binary size

| Build | Size (x86_64-unknown-linux-gnu, stripped, LTO) |
|---|---|
| default (includes the `backlog migrate` reader) | 8.96 MB |
| `--no-default-features` (no NUON reader) | 6.17 MB |

Other targets are built by the release workflow only; they could not be built on the development machine.

## CI and releases

`.github/workflows/ci.yml` runs on every push to `develop` and `main` and on pull requests: `cargo fmt --check`,
`cargo nextest run --locked` on Linux and macOS, and a Windows build (`cargo build --all-targets`). Actions are pinned to
their major tags and the build is cached with `Swatinem/rust-cache`.

`.github/workflows/release.yml` runs on a `v*` tag. It first checks that the tag equals the version in `Cargo.toml`
(through `cargo metadata`), then builds `--release` (fat LTO, stripped, `panic = abort`) for the seven targets above,
names each `backlog-<triple>[.exe]`, smoke-tests it with `--version` where the runner can execute it, writes
`SHA256SUMS`, and attaches everything to a GitHub release with `softprops/action-gh-release` (a tag with a `-` in it is
marked a prerelease). To release: bump the version in `Cargo.toml`, commit, `git tag vX.Y.Z`, push the tag.

**Cross-building: chosen, because.** Every target is built natively on a runner of its own architecture, and the musl
targets with `musl-tools` (`musl-gcc`) on that same runner: `x86_64` on `ubuntu-22.04` and `ubuntu-latest`, `aarch64` on
the GitHub-hosted `ubuntu-22.04-arm` and `ubuntu-24.04-arm` runners, macOS on `macos-latest` (the Intel build is a
`--target` build of the same toolchain), Windows on `windows-latest`. The one native piece in the dependency tree is
`ring` (TLS for `self update`), which needs a C compiler for the target; a native build has the matching compiler, linker
and libc without anything extra, whereas `cross` needs Docker images, and `cargo-zigbuild` adds Zig as a second toolchain
to pin and trust. The glibc build is on Ubuntu 22.04 so it runs on glibc 2.35 and later; the musl build is fully static.
The cost is that it needs GitHub's ARM runners (available for public repositories); if the repository is private, replace
those two matrix rows with `cargo-zigbuild --target aarch64-unknown-linux-{gnu.2.35,musl}` on `ubuntu-latest`.

**cargo-dist: not a clean fit, chosen not to use it, because.** `dist` (cargo-dist) packages each target as a tarball or
zip, writes per-archive `.sha256` files plus a unified `sha256.sum`, generates its own shell and PowerShell installers
and owns the release workflow (`dist generate` rewrites `release.yml`). This tool's contract is different and small: raw
binaries named `backlog-<triple>`, one `SHA256SUMS`, an `install.sh` we control, and a `self update` that selects an asset
by that name and verifies that file. Fitting `dist` to it would mean either changing the contract (archives to unpack in
`install.sh` and in `self update`, a different checksum file name) or switching off its archives, installers and
workflow generation and keeping a custom job anyway. A 100-line workflow we fully own is smaller than the configuration
that would bend `dist` to this shape. Revisit if the tool needs package-manager publishing (Homebrew, npm, MSI).
