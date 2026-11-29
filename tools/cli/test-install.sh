#!/usr/bin/env bash
# Tests install.sh (docs/cli.md#installing) with a fake release and a fake
# cargo, in a scratch HOME: nothing on this machine is touched.
#
#   tools/cli/test-install.sh

set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
installer="$repo/install.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0

check() { # description, command...
  local what="$1" out; shift
  if out="$("$@" 2>&1)"; then
    echo "ok   $what"
  else
    echo "FAIL $what"
    [ -z "$out" ] || printf '%s\n' "$out" | head -12 | sed 's/^/       | /'
    failures=$((failures + 1))
  fi
}
fails() { ! "$@"; }

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64|Linux-amd64) t=x86_64-linux ;;
  Linux-aarch64|Linux-arm64) t=aarch64-linux ;;
  Darwin-arm64) t=aarch64-macos ;;
  Darwin-x86_64) t=x86_64-macos ;;
  *) echo "skip: no release target for this system"; exit 0 ;;
esac
tag=cli-v9.9.9

# A fake release: a tarball holding a "necropsy" that prints its version.
rel="$work/releases/$tag"
mkdir -p "$rel" "$work/pkg"
printf '#!/bin/sh\necho "necropsy 9.9.9"\n' > "$work/pkg/necropsy"
chmod +x "$work/pkg/necropsy"
tar -czf "$rel/necropsy-$tag-$t.tar.gz" -C "$work/pkg" necropsy
(cd "$rel" && sha256sum "necropsy-$tag-$t.tar.gz" > SHA256SUMS 2>/dev/null || shasum -a 256 "necropsy-$tag-$t.tar.gz" > SHA256SUMS)
printf '[{"tag_name": "web-v1.0.0"}, {"tag_name": "%s"}]' "$tag" > "$work/releases.json"

# Runs the installer piped into sh, as `curl ... | sh` does, in a fresh HOME.
run() { # home, shell, extra env and args...
  local home="$1" shell="$2"; shift 2
  mkdir -p "$home"
  env -i PATH="/usr/bin:/bin" HOME="$home" SHELL="$shell" \
    NECROPSY_RELEASE_BASE="file://$work/releases" NECROPSY_API="file://$work/releases.json" \
    "$@" sh -s < "$installer"
}
export -f run
export work installer
has() { [ -f "$1" ] && grep -qF "$2" "$1"; }
count() { grep -cF "$2" "$1" 2>/dev/null || echo 0; }

h="$work/bash"
check "installs the newest cli release into ~/.local/bin" run "$h" /bin/bash
check "the binary is there and runs" sh -c "'$h/.local/bin/necropsy' version | grep -q 9.9.9"
check "bash: ~/.bashrc puts ~/.local/bin on PATH" has "$h/.bashrc" "export PATH=\"$h/.local/bin:\$PATH\""
run "$h" /bin/bash >/dev/null 2>&1
check "running again adds the PATH line once" test "$(count "$h/.bashrc" 'added by the necropsy installer')" = 1

h="$work/zsh"; mkdir -p "$h"; : > "$h/.bash_profile"
check "zsh: ~/.zshrc, not the bash files" bash -c "run '$h' /usr/bin/zsh >/dev/null && grep -qF '.local/bin' '$h/.zshrc' && ! grep -q necropsy '$h/.bash_profile'"

h="$work/fish"
check "fish: a conf.d file with fish_add_path" bash -c "run '$h' /usr/bin/fish >/dev/null && grep -qF 'fish_add_path -g \"$h/.local/bin\"' '$h/.config/fish/conf.d/necropsy.fish'"

h="$work/other"
check "another shell: ~/.profile" bash -c "run '$h' /bin/dash >/dev/null && grep -qF '.local/bin' '$h/.profile'"

h="$work/onpath"; mkdir -p "$h"
check "already on PATH: no shell file is changed" sh -c "env -i PATH='$h/.local/bin:/usr/bin:/bin' HOME='$h' SHELL=/bin/bash NECROPSY_RELEASE_BASE='file://$work/releases' NECROPSY_API='file://$work/releases.json' sh -s < '$installer' >/dev/null && [ ! -e '$h/.bashrc' ]"

h="$work/nopath"
check "NECROPSY_NO_MODIFY_PATH leaves the shell alone" sh -c "env -i PATH=/usr/bin:/bin HOME='$h' SHELL=/bin/bash NECROPSY_NO_MODIFY_PATH=1 NECROPSY_RELEASE_BASE='file://$work/releases' NECROPSY_API='file://$work/releases.json' sh -s < '$installer' >/dev/null && [ -x '$h/.local/bin/necropsy' ] && [ ! -e '$h/.bashrc' ]"

h="$work/dir"
check "NECROPSY_INSTALL_DIR and a pinned version" bash -c "run '$h' /bin/bash NECROPSY_INSTALL_DIR='$h/bin' NECROPSY_VERSION=$tag >/dev/null && [ -x '$h/bin/necropsy' ] && grep -qF '$h/bin' '$h/.bashrc'"

# A tampered release is refused, and nothing is installed or built instead.
cp -r "$work/releases" "$work/bad"
printf 'tampered' >> "$work/bad/$tag/necropsy-$tag-$t.tar.gz"
h="$work/tampered"
check "a build that fails its SHA-256 is refused" fails sh -c "env -i PATH=/usr/bin:/bin HOME='$h' SHELL=/bin/bash NECROPSY_RELEASE_BASE='file://$work/bad' NECROPSY_API='file://$work/releases.json' NECROPSY_CARGO=/nonexistent sh -s < '$installer'"
check "and nothing was installed" test ! -e "$h/.local/bin/necropsy"

check "a version that is not a release tag is refused" fails sh -c "env -i PATH=/usr/bin:/bin HOME='$work/v' NECROPSY_VERSION='1.0; rm -rf /' sh -s < '$installer'"

# No build for this system: falls back to cargo (a fake one here).
fake="$work/fakecargo"
cat > "$fake" <<'FAKE'
#!/bin/sh
# Pretends to be `cargo install ... --root DIR necropsy-cli`.
root=""
while [ $# -gt 0 ]; do [ "$1" = "--root" ] && root="$2"; shift; done
mkdir -p "$root/bin"
printf '#!/bin/sh\necho "necropsy 0.0.0-src"\n' > "$root/bin/necropsy"
chmod +x "$root/bin/necropsy"
FAKE
chmod +x "$fake"
h="$work/src"
check "no release for this system: builds with cargo" sh -c "env -i PATH=/usr/bin:/bin HOME='$h' SHELL=/bin/bash NECROPSY_RELEASE_BASE='file://$work/none' NECROPSY_API='file://$work/releases.json' NECROPSY_CARGO='$fake' sh -s < '$installer' >/dev/null && '$h/.local/bin/necropsy' version | grep -q src"
h="$work/nocargo"
check "and without cargo it says how to get it" sh -c "env -i PATH=/usr/bin:/bin HOME='$h' SHELL=/bin/bash NECROPSY_RELEASE_BASE='file://$work/none' NECROPSY_API='file://$work/releases.json' NECROPSY_CARGO=/nonexistent sh -s < '$installer' 2>&1 | grep -q rustup.rs"

# The AUR package builds the version the workspace says.
ws="$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml" | head -n 1)"
check "PKGBUILD pkgver is the workspace version ($ws)" grep -qx "pkgver=$ws" "$repo/packaging/aur/necropsy/PKGBUILD"
check ".SRCINFO matches the PKGBUILD" sh -c "grep -qx '	pkgver = $ws' '$repo/packaging/aur/necropsy/.SRCINFO' && grep -qF 'tag=cli-v$ws' '$repo/packaging/aur/necropsy/.SRCINFO'"
check "PKGBUILD is valid bash" bash -n "$repo/packaging/aur/necropsy/PKGBUILD"

if [ "$failures" -gt 0 ]; then
  echo "$failures failed"
  exit 1
fi
echo "install.sh: ok"
