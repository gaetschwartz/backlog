# Progress

Done:
- Nushell tool read; baseline compared in a scratch worktree.
- Design (docs/design.md): TOML format, JSON raw output, `backlog migrate`.
- Core commands, pin refs, locks, check, hooks (git shim, Claude guard), skill, init, self, install.sh, CI, README.
- Tests (`cargo nextest run`): guard, hooks, init, self, install script, entry/seal, legacy fixtures, CLI round trips.
- Parity check against the Nushell baseline on a migrated clone of a real 196-entry repository.

Remaining: nothing planned. Release workflow and Windows/macOS/musl builds are untested (no runner, no cross toolchain).
