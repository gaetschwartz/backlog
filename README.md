# backlog

A project backlog stored as one sealed [TOML](https://toml.io) file per entry, managed by a single native binary. Every
entry cites code locations and pins the commit it was written against, so the cited lines can still be shown after the
code has moved. Every entry carries a content seal, an integrity checksum: a file that was changed outside the tool is
caught by `check`. The seal is not a security boundary (anyone who can write the file can compute it); the Claude Code
hooks and the review of `git diff` are what guard the entries.

`backlog` replaces the Nushell tool `backlog-nu` (same commands and ideas, one binary, a new on-disk format and one
explicit migration). It needs `git` at run time and nothing else.

## Install

```sh
cargo binstall --git https://github.com/gaetschwartz/backlog backlog
backlog init            # inside a git repository
```

Without Rust:

```sh
curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh
```

Keep the `--git` option: the crate called `backlog` on crates.io is a different project.

`install.sh` downloads the binary for your platform from the latest GitHub release, verifies it against the release's
`SHA256SUMS`, and installs it to `~/.local/bin` (no root, no sudo). See "Installation" for the options.

## Usage

```
backlog create [--tags ingest] [--no-infer] [--allow-duplicate] --priority 2 "note text" crates/mail/src/idle.rs:123-321 README.md
backlog edit ID [--tags A,B] [--priority N] [--note TEXT] [--blocked-by IDS] [LOCATION...]
backlog edit ID --adopt
backlog list [-n N] [-s FIELDS] [--priority 1,2] [--tag a,b] [--commit SHA] [--since D] [--until D] [--path TEXT]
             [--glob PATTERN,...] [--resolved | --all | --ready | --blocked] [-r]
backlog search QUERY [--regex] [same flags as list]
backlog show ID [-A N] [-B N] [-C N] [--now] [-r]
backlog locate ID... [-r]
backlog resolve ID... [--note TEXT]
backlog reopen ID...
backlog rm [--force] ID...
backlog tags [-r]
backlog tags --of PATH... [-r]
backlog tags rename OLD NEW
backlog check [--staged] [-r]
backlog repin [ID...] [--dry]
backlog gc-refs [--dry]
backlog repair-refs [--dry]
backlog init [flags]
backlog self install [--dir DIR] [--force]
backlog self update [--check] [--version X.Y.Z]
backlog migrate [--dry-run] [-r] [--no-files] [--remove-vendored]
```

A note or query that starts with a dash goes after a double dash: `backlog create --tags ui --priority 2 -- "- note" README.md`.

- **Ids** are accepted case-insensitively and as a unique prefix of at least 3 characters (`backlog show a1b`). Output
  always uses the canonical id. A prefix that matches several entries, or is shorter than 3 characters, is an error
  (the first names the candidates). `--blocked-by` takes the same forms.
- **Locations** are `path[:start[-end]]`. The line spec is read from the text after the last colon, and only when it is
  `digits` or `digits-digits`; otherwise the whole argument is the path. A path may be written `./x`, with backslashes,
  as an absolute path inside the repository, or relative to the current directory (the repository-relative reading is
  tried first, then the current-directory one; the first that exists at `HEAD` wins). The stored form is relative to the
  repository root with forward slashes, and `location: <stored>` is printed on stderr when it differs from what was
  typed. `list`/`search` `--path`/`--glob` and `tags --of` normalise the same way. `create` refuses a path that is
  missing at `HEAD` and a range beyond the end of the file at `HEAD`.
- **Files with uncommitted changes.** Line numbers are read as working-tree lines. Lines inside unchanged text are
  accepted and stored at their `HEAD` line numbers (`location: main.rs:12-14 (lines 10-12 at HEAD)` on stderr); lines
  that touch uncommitted text are refused (`these lines are uncommitted; commit first, cite the bare path, or cite
  unchanged lines`). A file that is new or untracked is refused (`is not committed yet`), even as a bare path. On a
  tracked file the bare path always works.
- **The entry line.** Every command that reports one entry names it the same way, `` `<id>` (P<priority>) <summary> ``: the
  backtick-quoted canonical id, the priority, and the first non-empty line of the note with whitespace collapsed and cut
  to 72 characters (`…` when cut). `create` still prints only the bare id on stdout (`id=$(backlog create ...)`) and
  prints `recorded <line>` on stderr. `edit`, `resolve`, `reopen`, `rm` and `tags rename` print `<verb> <line>` on stdout:
  ``resolved `a1b2c3` (P2) fingerprint ignores same-size edits that keep the mtime``. `show` starts with the line (after
  the seal `WARNING` when there is one). `list` and `search` keep their table rows, and their `-r` rows (like `show -r`)
  carry the same text as `line`. Agents quote these lines in their reports.
- **Duplicates.** `create` refuses a note that matches (after trimming) an open entry citing exactly the same locations,
  and names it (`already recorded as <id> (P<n>); nothing created`); `--allow-duplicate` creates it anyway. Open entries
  whose locations merely overlap the new ones are listed as `note: open entries already cite ...` lines on stderr (at
  most three), and the entry is still created.
- **`edit`** changes the given fields. `--blocked-by ""` clears the list. Locations given as arguments replace the whole
  list; they are validated like `create` and re-pin the entry (`added_at_commit` becomes the commit the pin chooser
  picks, normally `HEAD`, and a pin ref for it is added beside the existing ones; `added` stays). Every edit re-validates and re-seals, and writes nothing when
  validation fails.
- **`edit --adopt`** is the only way to accept a file edited by hand. It is exclusive with every other option, reads the
  file as it is on disk, runs the full validation (id equals file name, tags within the configured vocabulary, locations resolve at the
  pinned commit when that commit exists, `added_at_commit` is one of the id's pinned commits when the id has any pin ref),
  and only then re-seals and rewrites the file in canonical formatting. On failure it prints every error and leaves the
  file untouched. Approving it is the user's call: the Claude Code hook turns an agent's `edit --adopt` (and `migrate`)
  into a prompt for the user instead of letting it run.
- **`list` and `search`** sort on a comma-separated field list (`priority`, `added`, `id`; default
  `priority,added`). A `-` prefix reverses a field: `--sort=-added`. `id` is always the final key, so the order is total. `--since` and `--until` take a date, a datetime or a duration (`7day`, `2wk`). A
  bare date (`2026-10-05`) means the whole local day: `--since` starts at 00:00 and `--until` ends at 23:59:59.
  `--tag a,b` keeps entries carrying any of the tags, and `search` also matches tags. The words of a `search` query are
  joined with single spaces: `backlog search a b c` looks for `a b c`. `--path` is a substring of a location path (entries without locations never match); `--glob PATTERN[,PATTERN...]` (repeatable) keeps entries with a location matching any glob (`*` stays inside a directory, `**` crosses; a directory location such as `crates/mail` matches `crates/mail/**`), combined with the other filters; `--commit` is a prefix of
  `added_at_commit`. Times display in local time.
- **Open and resolved.** `list` and `search` show open entries only. `--resolved` shows only resolved entries and `--all`
  both (resolved lines end with `[resolved DATE]`). `--ready` keeps open entries with no open blocker, `--blocked` open
  entries with at least one blocker that is open or missing (a dangling id also stays a `check` error). A resolved blocker
  does not block. `--ready` and `--blocked` only make sense for open entries, so they conflict with each other and with
  `--resolved` and `--all`, as do `--resolved` and `--all`; clap reports a usage error. Both combine with every other filter.
- **Seal failures and merge conflicts in `list`/`search`.** A row whose seal fails ends with ` [SEAL MISMATCH]`, and the
  command prints `N entries fail their seal; run backlog check` on stderr (`1 entry fails its seal`); `-r` rows always
  carry `seal_ok`. An entry file in an unresolved merge conflict is skipped and named on stderr (`skipped N entries with
  an unresolved merge conflict: ...; run backlog check`). Messages that count entries say `1 entry` in the singular.
- **`resolve`** marks entries resolved: it sets `status = "resolved"`, `resolved` (now), `resolved_at_commit` (`HEAD`) and,
  with `--note`, `resolution`, then re-seals and rewrites the file on the latest schema under the per-entry lock. Pin refs
  are kept. Several ids are processed in turn and each outcome is printed (`resolved <line>`, `<id> is already resolved` for a
  no-op that rewrites nothing, or an error on stderr); the exit status is non-zero if any id failed, and the others are
  still applied. An entry that is invalid under the current config (too few tags, a malformed field) is refused with its problems
  instead of being sealed as is; fix it with `backlog edit`. A tag that has since left the closed vocabulary does not make
  an entry invalid: `resolve`, `reopen` and an `edit` of `--priority`, `--note`, `--blocked-by` or the locations still
  work, and `check` only warns (`tag "x" is no longer in the configured tags (N entries: ids); ...`). The vocabulary is enforced when a tag is
  added, by `create --tags` or `edit --tags`. **`reopen`** clears the resolution and sets the entry back to open.
  **`rm`** is for entries recorded by mistake: it warns on stderr when other entries still list the removed id in
  `blocked_by` (they then show a dangling blocker error in `check`) and removes it anyway. It refuses a file that does not
  parse and points at `rm --force ID`, which deletes it (`removed <id> (unparseable)`; a parseable entry prints `removed <line>`). On an entry in a removed-on-one-side merge conflict, `rm` also stages the deletion (`staged the deletion of <path>`).
- **`tags rename OLD NEW`** renames a tag in the vocabulary (comments and layout of `.config.toml` are kept) and on every
  entry that carries it, re-sealing each (`retagged <line>`). When a closed vocabulary exists and `OLD` is no longer in it
  (it was already removed from the config), `NEW` is appended to the vocabulary instead (`added NEW to the vocabulary`,
  printed before the retag lines). It refuses a `NEW` already in the vocabulary, and an `OLD` that is neither in the
  vocabulary nor on any entry.
- **Dependencies.** `blocked_by` is stored; the reverse is not. `show` prints `blocks: x, y` by scanning every entry
  (`show -r` has a `blocks` array), `edit --blocked-by` (and `edit --adopt`) refuses a change that closes a `blocked_by` cycle, and `check` reports any cycle as an error naming its ids in order
  (`a -> b -> a`), once per cycle.
- **`-r` / `--raw`** prints the filtered, sorted and limited records (or the check findings) as JSON on stdout, nothing on
  stderr: `backlog list -r | jq '.[] | select(.priority == 1)'`.
- **`show`** prints each location with line numbers, the cited lines marked `>`, and `-A`/`-B`/`-C` lines of context
  (default 3 each, clamped to the file), read from the pinned commit. It reports how many commits the pin is behind
  `HEAD` (`1 commit behind HEAD`, or `not an ancestor of HEAD` after a history rewrite) and whether each file changed
  since. When neither the pin ref nor `added_at_commit` exists in the clone, the lines shown are the ones at `HEAD`, and a
  notice says so and points at `backlog repin`. The entry line comes first; an entry that fails its seal starts with a `WARNING` line, then the entry line. `show -r`
  prints the record with expanded `lines` (`n`, `text`, `cited`) and the `ref` that was used. A resolved entry also
  prints `resolved: <time> in <sha>` and `resolution:` lines, and every entry its `blocks:` line. The sha is the commit
  that introduced the resolved status into the entry file (`(not committed yet)` before that; `resolved_in_commit` in
  the JSON, with `resolution` and `resolved_at_commit`, which stays `HEAD` at the moment of `resolve`).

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
whose pinned commit is missing from the clone is an error naming the id and saying to re-pin with `backlog repin <id>` or `backlog edit <id> <locations>`. Resolved entries can be located too.

### check

`check` exits non-zero on any error and validates:

- the config (`.config.toml`, required, not sealed) and every entry;
- the seal of every entry;
- file name against id, id uniqueness, `blocked_by` targets (unknown ids, and cycles with the ids in order), tags (charset, `tags_required`; the configured vocabulary is checked when a tag is added, see below);
- a warning, never an error, for every tag that entries carry and the closed vocabulary no longer lists: one warning per tag, on `.config.toml`, naming the entries (`tag "ui" is no longer in the configured tags (2 entries: id1, id2); restore it in .config.toml or run backlog tags rename ui <new>`). Narrowing the vocabulary never fails sealed entries;
- a warning, never an error, for every tag with globs that none of the entry's locations match, unless its `out_of_scope` is `allow`;
- a warning, never an error, for every entry still on an older schema (`N entries on schema 1, run `backlog migrate``) and for an older config;
- a warning, never an error, for a skill, rule, git hook or Claude Code hook entry that backlog manages and that is out of date (`skill: .claude/skills/backlog/SKILL.md is out of date, run `backlog migrate``), or that was edited locally at the current version (`... is locally modified; `backlog init --force-skill` restores it`). It is silent when the feature is off in `[install]`, when the file is absent, when the file is not backlog's own, and when the file was written by a newer binary. See "Refreshing the managed files";
- a warning when `[install] git_hook = true` and this clone has no pre-commit hook (`git hook: not installed in this clone; run backlog migrate`; hooks are not versioned by git). It is silent when the `CI` environment variable is non-empty;
- an error for an entry file in an unresolved merge conflict (unmerged index stages, or conflict markers in the file), with the recipe: `git checkout --ours|--theirs <path>` to take one side, `git add <path>`, then re-apply the other side's change with `backlog edit <id>`. When the entry was removed on one side and edited on the other, keep it with `git add <path>` or drop it with `backlog rm <id>`, which also stages the deletion (`staged the deletion of <path>`) and so clears the conflict. `show`, `edit`, `resolve`, `reopen` and `repin` refuse such an entry with the same recipe (`rm` refuses only the content conflict); `list` and `search` skip it and name it;
- that the backlog directory holds only `<id>.toml` files and `.config.toml`: any other `*.toml` file (a hidden file, a
  name that is not an id) is an error naming the file, and a symlinked entry is an error;
- the pin refs `refs/backlog/<id>/<added_at_commit>`, in aggregate, never one finding per entry:
  - `pin refs: N entries have no local pin ref (normal in a fresh clone or CI); backlog repair-refs recreates them: ids` is one warning (fresh clones and CI have none; further refs for the same id are normal, since other branches carry files that name other commits). Entries whose pinned commit is absent from the clone are left out, since `repair-refs` cannot recreate those;
  - `pins: N entries pin commits that are not in this clone; fix each with backlog edit <id> <locations> after checking the lines at HEAD; backlog repin prints the command: ids` is one warning, for open entries; a resolved entry with an absent commit produces no pin warning;
  - `pins: N entries are pinned to commits that are on no remote branch; run backlog repin: ids` is one warning, for open entries, only when the repository has remote-tracking branches, and only for entries a `repin` could now pin to a remote commit (see "The pin chooser and `repin`"). While `HEAD` itself is on no remote branch there is nothing to do yet, so it stays quiet;
  - a pin ref whose value differs from the commit in its name is an error (`pin ref refs/backlog/<id>/<sha> points to <sha>, not to the commit it names`); `backlog repair-refs` repoints it;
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
min_version = "0.3.0"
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

`min_version` is the version gate: every command that finds a backlog (not only `create` and `resolve`) refuses to run when
the binary is older, and says to run `backlog self update`. The hooks stay fail-open, but print one line on stderr saying
the check was skipped for that reason. `backlog init --dir` and `backlog migrate` raise it when they write something an
older binary would misread (the pointer file, a stamped managed file). `[install]` records what `backlog init` set up,
and becomes its defaults on the next run.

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
replaces the whole set) refuse names outside a closed set. Only tags that are being added are checked: an entry that
carries a tag the vocabulary has since dropped keeps working (`edit --tags` may keep it, `resolve` and `reopen` ignore
it) and `check` warns. `backlog tags rename OLD NEW` renames a tag in the vocabulary and on every entry. `backlog tags` prints the vocabulary with its globs and the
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
added_at_commit = "<full sha of the pinned commit>"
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
binary makes the commands that read entries fail with a hint to run `backlog self update`.

### The seal

The seal is an integrity checksum: it detects a change made outside the tool (a hand edit, a bad merge, a tool that
rewrote the file). It is not a security boundary, since anyone who can write the file can recompute it. What stops an
agent from editing entries is the Claude Code hook (see "Hooks") and the review of `git diff`.

`seal` is the lowercase hex SHA-256 of the compact JSON of the entry without `seal`: fields in a fixed order
(`schema, id, added, added_at_commit, tags, priority, locations, note, blocked_by, status, resolved, resolved_at_commit, resolution`; the last three are omitted while the entry is open). Entries on an older schema keep the seal formula of their own schema, which is verified before the entry is upgraded in memory. It covers values, not file
formatting, so reformatting or reordering keys keeps it valid, and any value change breaks it. Entries are changed only
through `backlog create|edit|resolve|reopen|rm` (and `tags rename`, `repin`). A hand edit is re-accepted only through
`backlog edit <id> --adopt`, which the user runs. `list -r` and `show -r` print the seal's validity as `seal_ok`; `-r`
also prints the seal itself. **Agents must never copy or recompute a seal, and never run `--adopt` unless the user asks.**

`--adopt` cannot change what the repository vouches for. When the entry is tracked at `HEAD` it cannot change `added`;
`added_at_commit` must be one of the id's pinned commits when the id has any pin ref, else equal the tracked value. With
neither available (a fresh clone, an untracked entry) it is allowed and prints a warning.

### Pinned commits

Every pinned commit has its own ref, `refs/backlog/<id>/<added_at_commit>`, whose value is that commit; it keeps the commit
alive through amends, rebases and `git gc`. The refs are shared by every worktree of the repository while the entry files
belong to a branch, so an id can have several refs, one per commit that some branch's file names.

- `create` pins the commit the pin chooser picks (below), normally `HEAD`.
- `edit` with locations adds the ref for the newly chosen commit and leaves the existing refs of the id alone; when the
  commit does not change it adds nothing.
- `rm` deletes the file and, of the id's refs, only those that no other branch or worktree still names: a ref survives
  while some other local branch tip, or the HEAD of another worktree (a detached one included), has
  `<backlog dir>/<id>.toml` naming that commit. The current checkout does not count, since it stops tracking the file once
  the removal is committed. It prints `removed <line>` per entry and, when refs were kept, which ones and why; commit the
  deletion, and `gc-refs` drops the refs once nothing names them.
- `resolve` and `reopen` leave the refs alone: a resolved entry keeps its pin.
- `show` reads from `refs/backlog/<id>/<added_at_commit>`, else `added_at_commit`, else `HEAD` with a prominent notice.
- A new id is never one that has any ref.

The refs live in the local repository: push them (`git push origin 'refs/backlog/*'`) if other clones need them. A pin
on a commit that is on a remote branch needs no ref elsewhere: any clone that has fetched the branch has the commit, and
`show` falls back to `added_at_commit`.

### The pin chooser and `repin`

A pin that lives only on a local, unpushed commit becomes unreadable to everyone else (and, after a squash or a rebase, to
you). `create` and `edit` with locations therefore choose the commit to pin:

- `HEAD`, when the repository has no remote-tracking branches (nothing changes there) or `HEAD` is on one of them;
- otherwise the merge-base of `HEAD` with a remote branch (the upstream of `HEAD`, then `origin/HEAD`, then the other
  remote-tracking branches, first match), when every file the entry cites is identical there and at `HEAD`;
- otherwise `HEAD`, with `note: pinned to <sha>, which is not on any remote branch; run backlog repin after it is merged`.

`backlog repin [ID...] [--dry]` re-pins open entries whose pin is not in this clone or is on no remote branch; with no
ids, every such entry. It never chases an unpushed `HEAD`: when `HEAD` (or the pin the chooser would pick) is on no remote
branch it rewrites nothing and prints `nothing to repin yet: HEAD is not on a remote branch; push or merge first` (exit
0), or, when only some entries are deferred, `<id>: not repinned yet: ...` for those. Otherwise it translates the cited
lines to `HEAD` as `locate` does, so lines that moved update the stored locations (`repinned <id> <old> -> <new> (a:1 ->
a:5)`), and writes the new pin ref. An entry it cannot do alone is reported with the exact `backlog edit <id>
<locations>` command to run after checking the lines, and the exit status is 1: the pinned commit is missing from the
clone (the cited lines cannot be checked), or its lines were edited, deleted or their file removed since. Resolved
entries and entries without locations are skipped; with explicit ids, an entry whose pin is already on a remote branch is
re-pinned too (to the commit the chooser picks). `--dry` writes nothing. An entry in a merge conflict is refused.

### Collecting and recreating refs

```sh
backlog gc-refs [--dry]
backlog repair-refs [--dry]
```

`gc-refs` deletes the pin refs of an id for which no entry file exists anywhere it looks: the working tree, the index and
`HEAD` of the current checkout, every local branch, every remote-tracking branch, the HEAD, index and working tree of
the other worktrees, and every stash. An id that exists in any of them keeps all its refs, including refs for older
pinned commits; it reports how many it kept (`kept N pin ref(s) whose entry exists only in another branch, worktree or
stash`). `--dry` deletes nothing and lists what it would delete. It never runs on its own.

`repair-refs` is the additive counterpart: for every entry file in the working tree or index of the current checkout, it
creates `refs/backlog/<id>/<added_at_commit>` when it is missing. A commit that is not a full object id present in this
clone cannot be pinned: that entry is reported as unrepairable and nothing is created for it; the run ends with `N unrepairable: the commits are
not in this clone; fix each with backlog edit <id> <locations> (backlog repin prints the command)`. It also repoints a pin ref whose value differs from the commit in its name. It prints each
created or repointed ref and a summary (`created N, repointed N, already fine N, unrepairable N`), is idempotent, never
deletes a ref and never rewrites an entry. `--dry` changes nothing.

### Writes and locks

An entry file is written to a hidden temporary file beside it and renamed over the original, so a crash never leaves a
truncated entry. `create`, `edit`, `edit --adopt`, `resolve`, `reopen` and `rm` hold a per-entry lock for the whole read-modify-write: an
atomic `mkdir` of `<git common dir>/backlog/locks/<id>.lock` (outside the backlog directory, shared by all worktrees),
taken before the entry is read. A second command waits briefly and then fails with a message naming the holder. A lock
whose process is gone (checked on Windows too) is broken at once, and one older than two minutes is broken as stale.
`repin` and `tags rename` take the same locks. Earlier releases kept locks in `<git common dir>/backlog-nu/locks`; that
directory is abandoned and may be deleted.

## Environment

| Variable | Meaning |
|---|---|
| `BACKLOG_PATH` | The backlog directory. Empty counts as unset. A relative value is resolved against the current directory. |
| `CI` | When non-empty, `check` does not warn that the git pre-commit hook is missing from this clone. |
| `CLAUDE_PROJECT_DIR` | Set by Claude Code; the hooks look for the backlog from the payload `cwd`, then from here. |

### Finding the backlog

One function, reading only the filesystem, finds the backlog for every command (and for the Claude Code hooks):

1. `BACKLOG_PATH`, when set and not empty.
2. Otherwise a walk up from the current directory. At each directory, first a pointer file `.backlog.toml` (`dir = "<path>"`,
   relative to the directory holding the pointer, naming a directory that has a `.config.toml`), then
   `backlog/.config.toml`. The walk stops at the repository root, the first directory that contains `.git`.

A pointer file is written, and tracked in git, by `backlog init --dir X` when `X` is not `backlog`. A pointer that is
absolute, leaves the repository or names a directory without `.config.toml` is an error (`cannot use the pointer file`).
`init --dir` refuses to create a second backlog beside an existing `backlog/` and to contradict an existing pointer.

Every command except `init`, `self` and `hook` needs a backlog. Without one it fails with

```
error: no backlog found from <cwd> (looked for backlog/.config.toml or .backlog.toml upward)
  help: run backlog init in the repository root
```

(`; not inside a git repository` is appended outside a repository. `migrate` fails the same way; its lookup also accepts
a `backlog/` directory that still holds a legacy `.config.nuon`.) Git commands always run in the repository that contains the backlog directory, so location paths mean
the same thing wherever you invoke from.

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

### cargo binstall

```sh
cargo binstall --git https://github.com/gaetschwartz/backlog backlog
cargo binstall --git https://github.com/gaetschwartz/backlog --force \
  --pkg-url '{ repo }/releases/download/edge/{ name }-{ target }{ archive-suffix }' backlog
```

The first command installs the released binary of the version in `Cargo.toml` on `develop`. The second installs the build
of the newest commit, which carries the same version number until the next release; `--force` replaces an installed binary
of that version. [`cargo binstall`](https://github.com/cargo-bins/cargo-binstall) downloads over HTTPS and does not read
`SHA256SUMS`; `install.sh` and `backlog self update` do.

### install.sh

```sh
curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh
curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh -s -- --dir ~/bin --version 0.3.0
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

It asks, with the default shown: the backlog directory (`backlog`, relative to the repository root; skipped when a backlog
is already found from here, or `--dir` or `BACKLOG_PATH` names one), the tags (a comma list, empty for free tags) and the
minimum tags per entry (`0`, or `1` with a list), only when `.config.toml` does not exist yet, and whether to install the git pre-commit hook, the Claude Code hooks and the Claude
Code skill with its rule (all yes). Before it writes anything it prints the plan, naming every file it will
create or change, and asks for confirmation. It then writes:

- `<backlog dir>/.config.toml` (only when absent: `schema`, `tags`, `tags_required` and `min_version`, the running version) and always the
  `[install]` record of the answers;
- when the backlog directory is not `backlog`, the pointer file `.backlog.toml` at the repository top level
  (`dir = "docs/backlog"`), which is what makes the directory discoverable from anywhere in the repository. Commit it.
  `init` also raises `min_version` then, since an older binary cannot follow a pointer. It refuses a `--dir` that would
  create a second backlog beside an existing `backlog/.config.toml`, and one that contradicts the pointer already there;
- `<git common dir>/hooks/pre-commit`, the shim described under "Git pre-commit hook";
- the hooks in `.claude/settings.json`, merged with the existing JSON: other keys and other hooks are never touched, a key
  keeps its position, and our two entries are added only when absent;
- `.claude/skills/backlog/SKILL.md`, the skill embedded in the binary, and `.claude/rules/backlog.md`, the short rule
  Claude Code loads in every session.

Older releases also installed a Justfile module (`backlog.Justfile` and a `mod backlog` line). It is gone: `init`,
`migrate` and `check` ignore any copy still in a repository, and the `justfile` key in `[install]` is tolerated and
unused. Delete the file and the line when convenient.

Running it again changes nothing and says `already up to date` per item; the recorded answers are its defaults. Flags:

| Flag | Meaning |
|---|---|
| `--yes`, `-y` | take the default (or the recorded answer) for every question and skip the confirmation; without a terminal and without `--yes` it fails instead of waiting |
| `--dry-run` | print the plan and change nothing |
| `--tags a,b` | the closed tag set of a new backlog (omitted: any tag is accepted) |
| `--tags-required N` | the minimum number of tags per entry of a new backlog |
| `--dir PATH` | the backlog directory (relative to the current directory, inside the repository); a directory other than `backlog` gets a `.backlog.toml` pointer |
| `--no-git-hook`, `--no-claude-hook`, `--no-skill` | leave that feature out (the positive forms `--git-hook`, ... answer yes without asking) |
| `--force-skill` | overwrite a `SKILL.md` or rule file that backlog does not manage, that was edited locally, or that a newer binary wrote |

It refuses, and writes nothing at all, when it would have to write through a symlinked hook, chain over an existing
`pre-commit.before-backlog`, parse a `settings.json` that is not a JSON object, or overwrite a skill file it does not
manage. Commit the result.

### Windows

- Git for Windows is required: `backlog` runs `git`, the git pre-commit hook is a `sh` script that git runs with its own
  `sh`, and Claude Code runs the hook commands in Git Bash (see "Claude Code hooks").
- Locations may be written with backslashes or as absolute paths; they are stored with forward slashes relative to the
  repository root. A path is compared case-insensitively against the repository root, and a name that differs from the
  tracked one only in case is refused with a `did you mean` hint.
- A lock left by a crashed process is detected and broken at once, as on Unix.
- A checkout with `core.autocrlf` (CRLF line endings) does not make `check` report the skill, rule or git hook as modified.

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
        "matcher": "*",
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

**Shell requirement.** The hook commands are POSIX `sh`. Claude Code runs hook commands in Git Bash on Windows by
default, so Git for Windows must be installed; Claude Code falls back to PowerShell only when Git Bash is missing, and
there the `command -v ... || { ...; }; exec ...` wrapper does not parse, so the hooks fail. (Claude Code also has a
per-hook `shell` field; these entries do not set it.)

**Finding the backlog.** Both hooks use the same discovery as the CLI (see "Finding the backlog"), starting from the
`cwd` in the hook payload, which follows the agent's `cd`, then from `CLAUDE_PROJECT_DIR`. A session started in a
subdirectory, or in a parent of the repository, is guarded. When `min_version` is newer than the binary, the hooks print
one stderr line saying so and skip their work (they stay fail-open).

- **PreToolUse** (`backlog hook pre`) is path-based and decides per call, for the target of the call, not for the tool:
  - `Edit`, `Write`, `MultiEdit`, `NotebookEdit` and MCP tools are denied when a path field of the input (`file_path`,
    `path`, `relative_path`, `notebook_path`, `paths`, `source`, `destination`) names an entry file
    (`<backlog dir>/<id>.toml`), after resolving it against the payload `cwd`. An MCP tool is guarded when its name
    contains a write verb (`save`, `write`, `edit`, `replace`, `delete`, `remove`, `move`, `create`, `append`, `patch`,
    `insert`, `update`, ..., or `set` as a whole word), or when no word of its name starts with a read-like verb; a tool
    named for a read (`display`, `view`, `show`, `preview`, `open`, `upload`, `attach`, `inspect`, `screenshot`, `get`,
    `read`, `list`, ...) and containing no write verb is passive even with an entry path. A scoped replace
    (`replace_in_files`) is denied when its scope covers the entry files.
  - `Bash`, `PowerShell` and shell-like MCP tools are classified command by command with a tokenizer. They are denied
    when a command would delete, move, overwrite or write an entry file: redirects, `rm`, `mv`, `cp` onto an entry
    (a `cp`/`Copy-Item`/`copy` that only reads an entry as its source is fine), `sed -i`, `patch` aimed at an entry or run
    inside the backlog directory, `Remove-Item`, `Set-Content`, `Out-File` and so on. PowerShell `if`/`foreach` blocks and
    conditions are parsed. A path-producing stage (`Get-ChildItem`, `Get-Item`, `Resolve-Path`, `Select-String`,
    `Get-FileHash`) piped into a mutator is denied; a content-producing stage (`Get-Content`, `cat`, `type`) piped into a
    writer is allowed when the writer has an explicit target that is not an entry, and denied when it has none. Well-known
    variables (`$env:TEMP`, `$HOME`, ...) resolve. The deny reason names what was seen (`Set-Content writes
    backlog/abc123.toml`). `cmd //c ...` (and `/c`, `//k`, `/k`) from Bash goes through the PowerShell classifier. `git
    checkout <rev> -- <entry>` and `git restore --source=<rev>` / `-s <rev> <entry>` with a revision other than `HEAD` are
    denied; `git checkout --ours|--theirs`, `git checkout HEAD -- <entry>`, `git restore <path>`, `git restore --staged`,
    `git add`, `git stash` and `git merge` stay allowed. `node -e` and `python -c` one-liners that name an entry file are
    scanned for write-like words, `powershell -c` is classified as a nested command, and `-EncodedCommand` is denied
    whenever a backlog exists, since it cannot be inspected. Read-only commands (`cat`, `Get-Content`, `rg`,
    `Select-String`, ...) are allowlisted. `backlog <command>` itself is never seen as a mutation.
  - `backlog edit <id> --adopt` and `backlog migrate` get an `ask` decision: Claude Code prompts the user, who decides.
    `backlog migrate --dry-run` writes nothing and gets no decision.
  - `.config.toml` and everything else in the backlog directory stay writable by tools.
  - **Known gaps** (`check` still catches the result): script files (PowerShell or others), `git apply`, `git checkout
    <rev> <entry>` without `--`, `patch -p1 < x.diff` run from outside the backlog directory, `&` and `&&` separators
    inside `cmd /c`, paths fed through a pipeline in general, paths built dynamically at run time, and a bare-directory
    write by an external program (`robocopy` onto the backlog directory). `git commit --no-verify` is not blocked either.
- **PostToolUse** (`backlog hook post`) fingerprints the backlog directory and, only when it changed, runs `check`. **It
  never blocks**: it always exits 0, and findings are advisory context that says no tool call failed because of them and
  gives the fix. Only errors are reported, never warnings, and an unchanged set of problems is reported once per
  session. The session state records the fingerprint and the structured findings, in
  `<git common dir>/backlog/hook-state/`; when git does not know the directory it falls back to `<temp dir>/backlog-hooks`
  (the old default). Deleting either only makes the post hook report the current errors once more.
- An internal failure exits 1, which Claude Code treats as non-blocking.

What each hook gates: PreToolUse denies edits and shell mutations that target an entry file and asks for the re-sealing
commands; PostToolUse gates nothing; the git pre-commit hook rejects a commit whose staged backlog changes fail
`check --staged`. The git hook fails open when `backlog` is not on `PATH`, by design: a hook that failed there would fail
every commit.

### Claude Code skill

`.claude/skills/backlog/SKILL.md` teaches an agent when to use the backlog, the `backlog` commands, which entries it may
add on its own (found defects) and which need the user's yes (ideas, features), running `backlog tags` before `create`,
resolving an entry the moment it is done (`rm` is for mistakes), never editing a sealed file, copying or recomputing a
seal, or running `--adopt` or `migrate` unasked, and how to recover from each `check` finding. It is embedded in the
binary and carries a `<!-- managed by backlog init -->` marker and a version stamp (see "Refreshing the managed files");
`backlog init` and `backlog migrate` refresh it, and `init` refuses to touch a file that lacks the marker.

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
`backlog check` only warns (`N entries on schema 1, run `backlog migrate``; `1 entry` in the singular). `backlog migrate` brings everything to the
latest schema in one run, and it is run by the user: the Claude Code hook asks the user to approve an agent's `migrate`, and agents never recompute a seal by hand.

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

When entries were skipped, the run ends with `finished with N entries skipped` (`1 entry skipped` in the singular) and one hint, and the exit status is 1.

### Refreshing the managed files

`migrate` also refreshes the files `backlog init` manages, so an update of the binary needs no separate `init`. Only the
features recorded `true` in the config's `[install]` table are considered:

- the skill and the rule (`.claude/skills/backlog/SKILL.md`, `.claude/rules/backlog.md`), recognised by their
  `managed by backlog init` marker;
- the git `pre-commit` hook, recognised by its marker line;
- the hooks backlog put in `.claude/settings.json`, and only those entries: other keys and other hooks are never touched,
  and a backlog entry with an old matcher gets the current one.

The skill, the rule and the git hook carry a version stamp line (`<!-- backlog-version: X.Y.Z -->`, `# backlog-version: X.Y.Z`
in the hook). The comparison with the text this binary would write ignores the stamp and the line endings, so:

| State | What happens |
|---|---|
| same text, any stamp | `up_to_date`: a release bump alone changes nothing, and a CRLF checkout (`core.autocrlf`) does not warn |
| different text, older or no stamp | `update`: rewritten, keeping the file's line endings |
| different text, stamped by a newer binary | `left_untouched` (`written by backlog X, newer than this binary`) |
| different text, stamp equal to this binary's | `modified` (`locally modified; ... restores it`): left alone, `backlog init --force-skill` restores a skill or rule, `backlog init` the hook |
| not backlog's own, or a symlink | `left_untouched`, with the reason |
| missing, feature recorded `true` | `create`, as `init` would |

`migrate` never forces. `left_untouched` and `modified` do not make the exit status non-zero; `check` warns about
`update` and `modified`, and stays silent about `up_to_date` and a file written by a newer binary. Writing a stamped file
raises `min_version` to the running binary. The plan lists each file next to the config and the entries (`skill: update
.claude/skills/backlog/SKILL.md`, `skill: create .claude/rules/backlog.md`), `-r` adds a `files` array with `feature`
(`skill`, `git_hook`, `claude_hook`), `status` (`up_to_date`, `update`, `left_untouched`, `modified`, `create`), `path` and
an optional `note`, and `--dry-run` writes none of it. The data is migrated first, then the files; skipped entries do not
stop the files, but the exit status stays non-zero for them. `--no-files` restricts the run to the schema.

`migrate` works with or without the `legacy-migrate` cargo feature; the feature only adds the NUON step described next.

## Migrating from backlog-nu

A repository that vendored the Nushell tool (a `git subtree` such as `tools/backlog-nu`, NUON entries in
`backlog/*.nuon`) is converted by one command, run once in the repository:

```sh
backlog migrate            # add --dry-run to see the plan first
backlog migrate --remove-vendored
git add -A && git commit
```

It converts the entries, the config and the pin refs in place, and rewires the hooks and the skill link
to the new model: the git hook becomes the `backlog` shim (the old chained hook name is carried over), the old
`nu ... claude.nu` entries in `.claude/settings.json` are replaced by the `backlog hook` commands, the
`.claude/skills/backlog` symlink into the subtree becomes a directory with the embedded skill. A `mod backlog` line in the root justfile that
points into the subtree is left alone (it dangles after `--remove-vendored`; delete it). Entries are validated and their seals recomputed; it is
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
- `BACKLOG_PATH` is the only environment variable that selects the backlog (it replaces `BACKLOG_NU_PATH`); the hooks call `backlog` from `PATH`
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

The Claude guard row measured the guard of that release; the guard has since been rewritten (see "Claude Code hooks").
Deliberate differences: messages say `backlog` instead of `just backlog`; `edit` prints `edited <line>`; `-r` is JSON;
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

After those jobs pass on a push to `develop`, `ci.yml` calls `.github/workflows/release.yml`. It builds `--release` (fat
LTO, stripped, `panic = abort`) for the seven targets above, names each `backlog-<triple>[.exe]`, smoke-tests it with
`--version` where the runner can execute it, writes `SHA256SUMS`, and publishes the files:

- as the release `vX.Y.Z` of the version in `Cargo.toml`, when that release does not exist yet (a version with a `-` in it
  is marked a prerelease);
- as the prerelease `edge`, whose files every push replaces with the build of the newest commit.

To release: bump the version in `Cargo.toml` and push to `develop`; no tag is pushed by hand. When several pushes queue
up, only the newest one is built.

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
workflow generation and keeping a custom job anyway. A short workflow we fully own is smaller than the configuration
that would bend `dist` to this shape. Revisit if the tool needs package-manager publishing (Homebrew, npm, MSI).

## Licence

MIT or Apache-2.0, at your option: [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE).
