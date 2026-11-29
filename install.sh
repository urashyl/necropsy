#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Installs the necropsy command-line client (docs/cli.md) into ~/.local/bin and
# makes sure your shell looks there.
#
#   curl -fsSL https://raw.githubusercontent.com/urashyl/necropsy/main/install.sh | sh
#   sh install.sh [--version cli-vX.Y.Z] [--dir DIR] [--from-source] [--no-modify-path]
#
# It downloads the release build for this system and checks it against the
# release's SHA256SUMS. With no build for this system, or with --from-source,
# it compiles one with cargo instead: from this checkout when run from one,
# otherwise from the release's tag. Run it again to update.
#
# Environment (each also a flag above):
#   NECROPSY_VERSION       release tag, default the newest cli-v* release
#   NECROPSY_INSTALL_DIR   default ~/.local/bin
#   NECROPSY_FROM_SOURCE=1, NECROPSY_NO_MODIFY_PATH=1
set -eu

repo="urashyl/necropsy"
version="${NECROPSY_VERSION:-}"
dir="${NECROPSY_INSTALL_DIR:-$HOME/.local/bin}"
from_source="${NECROPSY_FROM_SOURCE:-}"
no_path="${NECROPSY_NO_MODIFY_PATH:-}"
# For tests and mirrors: where releases are downloaded from, and the cargo to use.
release_base="${NECROPSY_RELEASE_BASE:-https://github.com/$repo/releases/download}"
api="${NECROPSY_API:-https://api.github.com/repos/$repo/releases?per_page=30}"
cargo="${NECROPSY_CARGO:-cargo}"

say() { printf '%s\n' "$*"; }
die() { printf 'necropsy install: %s\n' "$*" >&2; [ -z "${work:-}" ] || : > "$work/failed"; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || die "--version needs a value"; version="$2"; shift 2 ;;
    --dir) [ $# -ge 2 ] || die "--dir needs a value"; dir="$2"; shift 2 ;;
    --from-source) from_source=1; shift ;;
    --no-modify-path) no_path=1; shift ;;
    -h|--help) sed -n '2,20p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown option $1" ;;
  esac
done

case "$version" in
  ""|cli-v[0-9]*) ;;
  *) die "a version is a release tag such as cli-v0.1.0" ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fetch() { # url, file
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --proto '=https,file' -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$2" "$1"
  else
    die "curl or wget is needed"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

target() {
  os="$(uname -s)"; arch="$(uname -m)"
  case "$os" in Linux) os=linux ;; Darwin) os=macos ;; *) return 1 ;; esac
  case "$arch" in x86_64|amd64) arch=x86_64 ;; aarch64|arm64) arch=aarch64 ;; *) return 1 ;; esac
  printf '%s-%s' "$arch" "$os"
}

latest() {
  fetch "$api" "$work/releases.json" || return 1
  grep -o '"tag_name": *"cli-v[^"]*"' "$work/releases.json" | head -n 1 | sed 's/.*"\(cli-v[^"]*\)"/\1/'
}

# Downloads and checks the release build; prints the binary's path.
download() {
  t="$(target)" || return 1
  [ -n "$version" ] || version="$(latest)" || return 1
  [ -n "$version" ] || return 1
  asset="necropsy-$version-$t.tar.gz"
  fetch "$release_base/$version/$asset" "$work/$asset" 2>/dev/null || return 1
  fetch "$release_base/$version/SHA256SUMS" "$work/SHA256SUMS" || die "the release has no SHA256SUMS"
  want="$(grep " $asset\$" "$work/SHA256SUMS" | cut -d' ' -f1)"
  [ -n "$want" ] || die "$asset is not in the release's SHA256SUMS"
  got="$(sha256 "$work/$asset")"
  [ "$want" = "$got" ] || die "$asset does not match its SHA-256 (want $want, got $got): not installed"
  mkdir "$work/unpack"
  tar -xzf "$work/$asset" -C "$work/unpack"
  [ -f "$work/unpack/necropsy" ] || die "$asset has no necropsy binary"
  printf '%s' "$work/unpack/necropsy"
}

# Builds with cargo; prints the binary's path.
build() {
  command -v "$cargo" >/dev/null 2>&1 \
    || die "no release build for this system and no cargo to build one: install Rust from https://rustup.rs and run this again"
  # Run as a file from a checkout (not piped into sh): build that checkout.
  here=""
  case "$0" in */install.sh|install.sh) here="$(cd "$(dirname "$0")" 2>/dev/null && pwd || true)" ;; esac
  if [ -n "$here" ] && [ -f "$here/crates/necropsy-cli/Cargo.toml" ]; then
    say "building from $here" >&2
    (cd "$here" && "$cargo" build --release --locked -p necropsy-cli >&2) || die "the build failed"
    printf '%s' "$here/target/release/necropsy"
  else
    [ -n "$version" ] || version="$(latest)" || true
    say "building ${version:-the main branch} from github.com/$repo" >&2
    set -- --git "https://github.com/$repo" --locked --root "$work/root" necropsy-cli
    [ -z "$version" ] || set -- "$@" --tag "$version"
    "$cargo" install "$@" >&2 || die "the build failed"
    printf '%s' "$work/root/bin/necropsy"
  fi
}

bin=""
if [ -z "$from_source" ]; then
  bin="$(download)" || bin=""
  # A release that fails its checks stops here: never fall back to something else.
  [ ! -f "$work/failed" ] || exit 1
  [ -n "$bin" ] || say "no release build for this system; building from source" >&2
fi
[ -n "$bin" ] || bin="$(build)"
[ ! -f "$work/failed" ] || exit 1

mkdir -p "$dir"
cp "$bin" "$dir/necropsy.new"
chmod 0755 "$dir/necropsy.new"
mv "$dir/necropsy.new" "$dir/necropsy"
say "installed $dir/necropsy"

# ---- PATH ----------------------------------------------------------------------

marker="# added by the necropsy installer"
on_path() { case ":$PATH:" in *":$1:"*) return 0 ;; *) return 1 ;; esac; }
add_line() { # file, line
  if [ -f "$1" ] && grep -qF "$marker" "$1"; then return 0; fi
  mkdir -p "$(dirname "$1")"
  printf '\n%s\n%s\n' "$marker" "$2" >> "$1"
  say "added $dir to PATH in $1"
}

if [ -n "$no_path" ]; then
  on_path "$dir" || say "$dir is not on your PATH; add it to use necropsy by name"
elif ! on_path "$dir"; then
  line="export PATH=\"$dir:\$PATH\""
  case "$(basename "${SHELL:-sh}")" in
    zsh) add_line "${ZDOTDIR:-$HOME}/.zshrc" "$line" ;;
    bash)
      add_line "$HOME/.bashrc" "$line"
      # Login shells (macOS terminals, ssh) read .bash_profile, which may not read .bashrc.
      [ ! -f "$HOME/.bash_profile" ] || add_line "$HOME/.bash_profile" "$line"
      ;;
    fish) add_line "${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/necropsy.fish" "fish_add_path -g \"$dir\"" ;;
    *) add_line "$HOME/.profile" "$line" ;;
  esac
  say "open a new terminal, or run: export PATH=\"$dir:\$PATH\""
fi

"$dir/necropsy" version || die "the installed binary does not run"
