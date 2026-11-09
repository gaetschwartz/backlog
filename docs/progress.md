# Progress

Done:
- Nushell tool read; baseline compared in a scratch worktree; parity checked on a migrated clone of a real 196-entry repository.
- Core: TOML entries sealed per file, pin refs, per-entry locks, `check`, `rm`, `gc-refs`, `repair-refs`, Claude Code hooks
  (guard, post advice), git pre-commit shim, embedded skill, `init`, `self install|update`, `install.sh`, CI and release workflows.
- Tags replace areas: a normalised `tags` list per entry; a free or closed vocabulary in `.config.toml` (list, table with
  descriptions, or table with globs and per-tag `out_of_scope`); `tags_required`; `backlog tags`; `init --tags --tags-required`.
- Schema chain: `src/schema/` with frozen `v1` and latest `v2`; read-verify-upgrade with each schema's own seal formula;
  reads never write, mutations rewrite one entry on the latest schema; `check` warns about outdated schemas.
- `backlog migrate [--dry-run] [-r]`: config chain and entry chain, idempotent, per-file locks, skips unverifiable entries;
  the NUON import (feature `legacy-migrate`) chains into it.
- Resolve instead of remove: `resolve [--note]`, `reopen`, `list`/`search` `--resolved|--all`, `rm` is for mistakes.
- Dependencies: `list --ready|--blocked`, `show` prints `blocks:`, `edit` refuses and `check` reports `blocked_by` cycles, `rm` warns about dependents.
- Globs: `globset` matching, tag inference on `create` (`--no-infer`), `out_of_scope` policy in `create`/`edit`/`check`,
  `list`/`search --glob`, `tags --of`.
- `backlog locate` and `show --now`: pinned locations translated to `HEAD` with `git blame --reverse`, tree-diff fallback.
- Tests (`cargo nextest run`): guard, hooks, init, self, install script, entry/seal, schema, config, migrate, legacy fixtures,
  locate scratch repos, CLI round trips.

Remaining: nothing planned. Release workflow and Windows/macOS/musl builds are untested (no runner, no cross toolchain).
