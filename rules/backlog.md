<!-- managed by backlog init -->
<!-- backlog-version: @VERSION@ -->

# Backlog

This repository records outstanding work with the `backlog` command: one sealed entry file per problem under the
backlog directory. The `backlog` skill holds the command reference and the recovery steps; load it before your first
backlog command in a session.

- **Record every issue the moment you find it, without asking.** A bug, a data loss, a stale doc, a shortcut worth
  revisiting, including one unrelated to the task at hand. An issue left only in the conversation is lost. Cite committed
  lines (or the bare path of a committed file): uncommitted lines and new files are refused.
- **Ask before recording anything else.** A design decision, a future idea, a feature or an improvement nobody reported
  as a defect is added only when the user says yes.
- **Look before touching code:** `backlog search <text>` or `backlog list --path <dir>` shows what is already recorded
  there.
- **Resolve an entry the moment its work is done:** `backlog resolve <id> --note "what was done"`. Commit entry changes
  with the work that caused them. When `backlog` says an entry is pinned off the remote, run `backlog repin` after the
  work is merged.
- **Never create, edit, move or delete a file in the backlog directory yourself;** every change goes through `backlog`.
  `edit --adopt` and `migrate` are the user's to run.
- **Mention an entry by quoting the line `backlog` printed for it** (`recorded ...`, `resolved ...`, the first line of
  `show`); never write your own. End a report that created, resolved, edited or removed entries with those lines.
