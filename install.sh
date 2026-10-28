#!/bin/sh
set -eu

REPO=${BACKLOG_INSTALL_REPO:-gaetschwartz/backlog}
BASE_URL=${BACKLOG_BASE_URL:-https://github.com/$REPO}
VERSION=${BACKLOG_VERSION:-}
INSTALL_DIR=${BACKLOG_INSTALL_DIR:-}
CHECKSUMS=SHA256SUMS

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  OK=$(printf '\033[32m'); WARN=$(printf '\033[33m'); BOLD=$(printf '\033[1m'); DIM=$(printf '\033[2m'); RESET=$(printf '\033[0m')
else
  OK=; WARN=; BOLD=; DIM=; RESET=
fi
if [ -t 2 ] && [ -z "${NO_COLOR:-}" ]; then
  ERR=$(printf '\033[1;31m'); ERR_RESET=$(printf '\033[0m')
else
  ERR=; ERR_RESET=
fi

say() { printf '%s\n' "$*"; }
die() { printf '%sbacklog install: error:%s %s\n' "$ERR" "$ERR_RESET" "$*" >&2; exit 1; }

usage() {
  cat <<'USAGE'
Install the backlog binary.

Usage: install.sh [--dir DIR] [--version X.Y.Z]

  --dir DIR        install into DIR (default: $BACKLOG_INSTALL_DIR or ~/.local/bin)
  --version X.Y.Z  install that release instead of the latest (or set BACKLOG_VERSION)
  -h, --help       show this help

The binary is verified against the release's SHA256SUMS before it is installed.
Nothing here needs root.
USAGE
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --dir) [ "$#" -ge 2 ] || die "--dir needs a value"; INSTALL_DIR=$2; shift 2 ;;
    --dir=*) INSTALL_DIR=${1#--dir=}; shift ;;
    --version) [ "$#" -ge 2 ] || die "--version needs a value"; VERSION=$2; shift 2 ;;
    --version=*) VERSION=${1#--version=}; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
done

detect_os() {
  case "$(uname -s)" in
    Linux) echo linux ;;
    Darwin) echo macos ;;
    MINGW*|MSYS*|CYGWIN*) die "on Windows download backlog-x86_64-pc-windows-msvc.exe from $BASE_URL/releases and run: backlog self install" ;;
    *) die "unsupported operating system: $(uname -s)" ;;
  esac
}

detect_arch() {
  case "$(uname -m)" in
    x86_64|amd64) arch=x86_64 ;;
    aarch64|arm64) arch=aarch64 ;;
    *) die "unsupported architecture: $(uname -m)" ;;
  esac
  if [ "$1" = macos ] && [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then
    arch=aarch64
  fi
  echo "$arch"
}

detect_libc() {
  case "$(ldd --version 2>&1 || true)" in
    *musl*) echo musl; return ;;
  esac
  for loader in /lib/ld-musl-*; do
    if [ -e "$loader" ]; then echo musl; return; fi
  done
  echo gnu
}

target_triple() {
  os=$(detect_os)
  arch=$(detect_arch "$os")
  case "$os" in
    macos) echo "$arch-apple-darwin" ;;
    linux) echo "$arch-unknown-linux-$(detect_libc)" ;;
  esac
}

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 -o "$2" "$1" || die "download failed: $1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$2" "$1" || die "download failed: $1"
  else
    die "neither curl nor wget is available"
  fi
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    die "neither sha256sum nor shasum is available; refusing to install an unverified binary"
  fi
}

expected_sum() {
  awk -v name="$2" '{ f = $2; sub(/^\*/, "", f); if (f == name) { print $1; exit } }' "$1" | tr 'A-F' 'a-f'
}

path_hint() {
  case "${SHELL:-}" in
    */fish) say "    fish_add_path $shown_dir" ;;
    */zsh) say "    export PATH=\"$shown_dir:\$PATH\""; say "  and put that line in ~/.zshrc to keep it" ;;
    */bash) say "    export PATH=\"$shown_dir:\$PATH\""; say "  and put that line in ~/.bashrc to keep it" ;;
    *) say "    export PATH=\"$shown_dir:\$PATH\""; say "  and put that line in ~/.profile to keep it" ;;
  esac
}

main() {
  triple=$(target_triple)
  asset="backlog-$triple"
  if [ -z "$INSTALL_DIR" ]; then
    [ -n "${HOME:-}" ] || die "HOME is not set; pass --dir"
    INSTALL_DIR=$HOME/.local/bin
  fi
  if [ -n "$VERSION" ]; then
    release_url="$BASE_URL/releases/download/v${VERSION#v}"
  else
    release_url="$BASE_URL/releases/latest/download"
  fi

  work=$(mktemp -d) || die "cannot create a temporary directory"
  trap 'rm -rf "$work"' EXIT HUP INT TERM

  say "${DIM}downloading $asset${RESET}"
  fetch "$release_url/$asset" "$work/$asset"
  fetch "$release_url/$CHECKSUMS" "$work/$CHECKSUMS"

  expected=$(expected_sum "$work/$CHECKSUMS" "$asset")
  [ -n "$expected" ] || die "$asset has no entry in $CHECKSUMS"
  actual=$(sha256_of "$work/$asset")
  [ "$expected" = "$actual" ] || die "checksum mismatch for $asset (expected $expected, got $actual); nothing was installed"

  mkdir -p "$INSTALL_DIR" || die "cannot create $INSTALL_DIR; pass --dir with a directory you own"
  staged="$INSTALL_DIR/.backlog.$$"
  cp "$work/$asset" "$staged" || die "cannot write to $INSTALL_DIR; pass --dir with a directory you own"
  chmod 755 "$staged"
  mv -f "$staged" "$INSTALL_DIR/backlog"

  installed=$("$INSTALL_DIR/backlog" --version 2>/dev/null || true)
  say "${OK}installed${RESET} ${BOLD}${installed:-backlog}${RESET} to $INSTALL_DIR/backlog"

  case ":${PATH:-}:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      shown_dir=$INSTALL_DIR
      if [ -n "${HOME:-}" ]; then
        case "$INSTALL_DIR" in
          "$HOME"/*) shown_dir="\$HOME/${INSTALL_DIR#"$HOME"/}" ;;
        esac
      fi
      say "${WARN}$INSTALL_DIR is not on your PATH${RESET}; add it with:"
      path_hint
      ;;
  esac
  say "next: run ${BOLD}backlog init${RESET} inside a git repository"
}

main
