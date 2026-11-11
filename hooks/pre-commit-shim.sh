#!/bin/sh
@MARKER@
# backlog-version: @VERSION@
unset GIT_DIR GIT_WORK_TREE
dir=@BACKLOG_REL@
hooks=$(dirname "$0")
if [ -x "$hooks/@CHAINED@" ]; then
  "$hooks/@CHAINED@" "$@" || exit $?
fi
if ! command -v backlog >/dev/null 2>&1; then
  echo "backlog: not installed; skipping the backlog check (install: https://github.com/gaetschwartz/backlog#install)" >&2
  exit 0
fi
exec backlog hook pre-commit "$dir"
