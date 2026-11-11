---
name: backlog
description: Use the project backlog (the backlog command line). Use when you find a bug, data loss, stale doc or shortcut worth recording; before touching a part of the code, to see what is already recorded; when work finishes an entry; or when a backlog check or hook reports a problem. The backlog lists outstanding work, one sealed file per entry; finished work is resolved, not deleted.
---
<!-- managed by backlog init -->
<!-- backlog-version: @VERSION@ -->

# Backlog

`backlog/` lists work to do: one sealed `<id>.toml` file per entry. Every entry cites code locations and pins
the commit it was written against. Run every operation through the `backlog` command; never edit, move or delete an
entry file yourself. The seal is an integrity checksum that catches changes made outside the tool; it is not a security
boundary, so the rule is yours to keep.

## Invoking it

Run `backlog <command>` from anywhere inside the repository. The backlog directory is `$BACKLOG_PATH` when set;
otherwise it is found by walking up from the current directory: at each level a `.backlog.toml` pointer file, then
`backlog/.config.toml`, stopping at the repository root.

- `backlog: command not found`: the binary is not installed. Tell the user; do not work around it by editing entry
  files. The install line is `curl -fsSL https://raw.githubusercontent.com/gaetschwartz/backlog/develop/install.sh | sh`.
- `no backlog found from <dir>`: this repository has none (or you are outside it). Tell the user; `backlog init` is theirs to run.
- `this repository requires backlog X or later`, or an entry on a newer schema (`run backlog self update`): the binary is
  too old. Run `backlog self update` (it needs no root and replaces only the binary), or tell the user to.

## When to use it

- **Before touching a part of the code:** `backlog search <text>` (matches note, location paths, id and tags) and
  `backlog list --path <dir>` (matches structured location paths only, so it misses an entry that names a path in its
  note alone). Read an entry with `backlog show <id>`.
- **An old entry cites lines you are about to act on:** run `backlog locate <id>` (or `backlog show <id> --now`) first. It maps each cited location to where it is at `HEAD` (`unchanged`, `modified`, `deleted`, `file-deleted`, with the commit that changed it, or `error` with a reason for one location that cannot be translated); trust `modified` and `approximate` results less, and re-read the code.
- **You find a defect:** run `backlog tags --of <the files>` to see which tags those paths imply (or `backlog tags` for the whole vocabulary), then record it at once with `create`; omitting `--tags` lets the tags be inferred from the locations. See "What you may add".
- **You finish work an entry describes:** `backlog resolve <id> --note "what was done"` the moment it is genuinely done. `rm` is only for entries recorded by mistake.
- **Choosing what to work on:** `backlog list --ready` shows open entries with no open blocker.
- **A check or hook message mentions the backlog:** see "Recovering".

## Commands

```
backlog create [--tags A,B] [--no-infer] [--allow-duplicate] --priority N [--blocked-by IDS] "note" path[:start[-end]]...
backlog edit ID [--tags A,B] [--priority N] [--note TEXT] [--blocked-by IDS] [LOCATION...]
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
backlog repair-refs [--dry]
backlog gc-refs [--dry]
```

- A note or query that starts with a dash goes after a double dash: `backlog create --tags ui --priority 2 -- "- note" README.md`.
  `search` joins several words: `backlog search lock timeout`.
- **Ids** may be given in any case and as a unique prefix of at least 3 characters (`backlog show a1b`); output uses the canonical id.
- `create` prints the new id on stdout and `recorded <line>` on stderr. At least one location is required. A location is `path[:start[-end]]`; `./x`, backslashes,
  absolute paths inside the repository and paths relative to the current directory all work, and the stored form is
  repository-relative (`location: <stored>` on stderr when it was rewritten). `create` refuses a missing path and a range
  past the end of the file at `HEAD`.
- **Cite committed lines.** In a file with uncommitted changes, lines inside unchanged text are accepted and stored at their
  `HEAD` numbers (`location: f.rs:12-14 (lines 10-12 at HEAD)`); lines that touch uncommitted text are refused, and so is a
  new or untracked file (`not committed yet`). Cite unchanged lines or the bare path, or commit first. A defect in code
  you are writing right now is fixed, not recorded.
- `create` refuses a note and locations identical to an open entry's (`already recorded as <id>`); pass `--allow-duplicate`
  only when it really is a second problem. `note: open entries already cite ...` on stderr lists entries that overlap the
  new locations: read them and `edit` the existing one instead if it is the same problem.
- `edit` changes only the fields given; locations given as arguments replace the whole list and re-pin the entry.
  `--blocked-by ""` clears the list. `--tags` replaces the whole tag set.
- **Pins.** Entries pin a commit. When the repository has remote branches and `HEAD` is on none of them, `create` and
  `edit` pin the merge-base if the cited files are identical there, else `HEAD` with `note: pinned to <sha>, which is not
  on any remote branch; run backlog repin after it is merged`. Run `backlog repin` (or `repin <id>`; `--dry` previews)
  once the work is merged, or when `check` or `show` says to. While `HEAD` is on no remote branch it only prints
  `nothing to repin yet: ... push or merge first` and changes nothing. It follows moved lines; an entry it reports as
  needing a manual edit is fixed with the `backlog edit <id> <locations>` command it prints, after you check the lines at `HEAD`.
- `list` and `search` sort with `-s` (`priority`, `added`, `id`; a `-` prefix reverses; default `priority,added`).
  `-r` prints JSON for filtering: `backlog list -r | jq '.[] | select(.priority == 1)'`.
- `list` and `search` show open entries only. `--resolved` shows only resolved ones, `--all` both. `--ready` lists open
  entries with no open blocker, `--blocked` open entries with at least one open (or missing) blocker; they apply to open
  entries only and cannot be combined with `--resolved` or `--all`. A resolved blocker does not block.
- `resolve` marks entries resolved (several ids at once; each is reported, a failure on one does not stop the others),
  records the time and `HEAD`, and keeps the note sealed with the entry. Resolving a resolved entry is a no-op notice.
  `reopen` undoes it. `show` prints the resolution (with the commit that recorded it) and `blocks:` (the entries that list this one in `blocked_by`).
- `backlog tags` lists the allowed tags (a closed set, or free names of lowercase letters, digits, `_` and `-`) and how many an entry needs; `create` adds the tags whose globs match any location to the `--tags` you pass (`--no-infer` disables that) and fails when too few remain or a new name is outside the set. A tag with globs expects at least one location inside them (`out_of_scope`: `allow`, `warn`, or `deny`, which refuses); `check` only warns about it. A tag that has left the vocabulary stays valid on old entries (`resolve`, `reopen` and other edits still work; `check` warns). `backlog tags rename OLD NEW` renames it in the vocabulary and on every entry. `list` and `search` take `--glob 'dir/**,*.rs'` to filter by location path. `--priority` is an integer from 1 (highest) to 5.
- `backlog self update`, `backlog init` and `backlog migrate` change the installation or the repository setup; run them
  only when the user asks. `migrate` is the only tool that re-seals entries on a schema upgrade: never recompute or
  hand-edit a seal, and never "fix" an old schema yourself. `migrate` also refreshes the managed skill, rule, git hook and
  Claude Code hooks (never a file that is not backlog's own, or that was edited locally); `check` warns when they are
  out of date, and the user runs `migrate`.

## What you may add

- **A found issue: add it yourself, without asking.** A bug, a data loss, a stale doc, a shortcut worth revisiting,
  something wrong or broken today. Add it the moment you find it; never leave it only in the conversation.
- **A design decision, a future idea, a potential feature, an improvement nobody reported as a defect: never add it on
  your own.** Ask the user, and add it only on a yes. When unsure which kind it is, ask.

Priority: 1 data loss, a security hole or a wrong result in production; 2 a silent failure or wrong behaviour a user can
hit; 3 a robustness gap or a latent bug; 4 performance or maintainability; 5 polish.

Write one entry per problem. The note says what is wrong and what it costs. Cite the lines that show it.

## Keeping entries true

- **Resolve an entry the moment it is done** (`backlog resolve <id> --note "..."`). Do not tick it, strike it through,
  edit its note to say "done" or delete it: resolving keeps the history and hides it from the default `list`.
- `backlog rm <id>` only removes an entry recorded by mistake or that turns out to be wrong; say so in your report. `rm`
  warns when other entries still list it in `blocked_by`: fix those with `backlog edit <id> --blocked-by ...`. `rm`
  refuses a file that does not parse; `rm --force <id>` deletes it, so name the file to the user before using it.
- `edit --blocked-by` refuses a dependency cycle and names the blocker to drop; `check` still reports cycles from hand edits or concurrent edits as errors.
- Rewrite an entry that is only partly fixed so it describes just what remains (`backlog edit <id> --note "..."`).
  Passing locations replaces the whole list.
- Commit the entry changes with the work that caused them.

## Never

- Create, edit, move or delete a file under `backlog/` by hand, with any tool. A hook denies the edit tools and shell
  commands that write an entry file, and a pre-commit hook rejects a broken entry. Never use `git commit --no-verify` to get past that hook.
- Copy or recompute a seal.
- Run `backlog edit <id> --adopt` or `backlog migrate` unless the user asks. They re-seal entries; the hook asks the user to approve them.

## Recovering

`backlog check` lists errors and warnings; `-r` prints them as JSON. A hook message with the same text is advisory:
it never blocks a command, and the command line keeps working.

| Message | Meaning and fix |
|---|---|
| `seal: does not match`, ` [SEAL MISMATCH]` in `list`, a `WARNING` line in `show` | The entry file was changed outside the tool; what it shows is unverified. `git restore <file>`, then redo the change with `backlog create` or `edit`. Never adopt unless the user asks. |
| a merge conflict in an entry (`unresolved merge conflict`; `show`, `edit`, `resolve` and `repin` refuse it; `list` skips it) | Take one side with `git checkout --ours <file>` or `--theirs <file>`, `git add <file>`, then re-apply the other side's change with `backlog edit <id>`. |
| `<id> was removed on one side and edited on the other` | Keep it with `git add <file>`, or drop it with `backlog rm <id>` (it also stages the deletion). |
| `the entry file ... is missing but this branch tracks it` | The file was deleted by hand while its pin refs still exist. `git restore <file>`. |
| `this checkout deletes entry ... pin refs are kept` or `the staged change deletes entry ...` (warning) | A `backlog rm` removed an entry that another branch or worktree still pins. Nothing is wrong: commit the deletion. `backlog gc-refs` drops the refs later. |
| `pin refs: N entries have no local pin ref` (warning) | A fresh clone or CI has no pin refs. `backlog repair-refs` recreates them for this checkout. |
| `pins: ... on no remote branch` (warning) | `backlog repin` (`--dry` previews), once the work is on a remote branch. |
| `pins: ... not in this clone` (warning) | The pinned commit is gone from this clone. Check the lines at `HEAD`, then run `backlog edit <id> <locations>` (`backlog repin` prints the command). |
| `pin ref ... points to ..., not to the commit it names` | `backlog repair-refs` repoints it. |
| `tag "x" is no longer in the configured tags (N entries: ...)` (warning) | The vocabulary dropped the tag. Nothing breaks; to move the entries to another tag, `backlog tags rename x NEW` (it also adds NEW to the vocabulary). |
| `N entries on schema 1, run backlog migrate` (warning) | Some entries are on an older schema. Reading works; changing an entry upgrades just that file. Tell the user; `backlog migrate` (`--dry-run` previews it) is theirs to run, and entries it skips (the seal does not verify, or the upgrade would be an invalid entry) are theirs to review. `resolve` and `reopen` refuse an invalid entry and name the problems; fix it with `backlog edit`. |
| `skill: ... is out of date`, `... is locally modified`, `git hook: not installed in this clone` (warning) | Managed files need a refresh. Tell the user; `backlog migrate` is theirs to run (`backlog init --force-skill` restores a locally modified skill). |
| `legacy pin ref` | The repository still has refs from the Nushell tool. Tell the user to run `backlog migrate` once. |
| `not an entry file` or `symlink` | A stray or linked file sits in the backlog directory. Name it to the user instead of deleting it; the user decides. |
| `blocked_by: dependency cycle a -> b -> a` | Entries block each other. Break the loop with `backlog edit <id> --blocked-by ...`. |
| `blocked_by: unknown id ...` | An entry lists a blocker that no longer exists (often a removed entry). `backlog edit <id> --blocked-by ...` with the remaining ids. |
| `location: ...` | A cited path or range no longer resolves at the pinned commit. Fix it with `backlog edit <id> <location>...`, or `resolve` / `rm` the entry if it is obsolete. |
| a pre-commit rejection | `backlog check --staged` repeats it. Undo a wrong staged deletion or a hand edit with `git restore --staged --worktree <file>`; unstage all backlog changes with `git restore --staged backlog`. Then redo the change through the command line. |

Every command that reports an entry names it with one canonical line, `` `<id>` (P<priority>) <summary> ``: `create` prints
`recorded <line>` on stderr (stdout stays the bare id), `edit`, `resolve`, `reopen` and `rm` print `edited|resolved|reopened|removed <line>`,
and `show` starts with it. Quote those lines when you mention an entry, and end a report that created, resolved, edited or removed
entries with them; do not format your own. `backlog rm` also prints a notice when other branches still pin the entry. After a successful `rm` the
entry is gone; do not repeat it. A resolved entry stays on disk and its pin refs are kept.
