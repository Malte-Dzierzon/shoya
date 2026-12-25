#!/bin/sh
# install.sh — one-line installer for shoya (Linux + macOS).
# Usage: curl -fsSL https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.sh | sh
# Installs the `shoya` binary plus the `sha` launcher into PREFIX.
# Fail closed: unknown platform, missing downloader/checksum tools, failed
# download, or checksum mismatch aborts without installing anything.
set -eu

REPO="Malte-Dzierzon/shoya"
VERSION="latest"
PREFIX="${HOME:-}/.local/bin"
YES=0
DRY=0
FROM_SOURCE=0

usage() {
  cat <<'USAGE'
Usage: install.sh [--version TAG] [--prefix DIR] [--yes] [--dry-run] [--from-source] [--help]

  --version TAG  release tag to install (default: latest release)
  --prefix DIR   install directory (default: ~/.local/bin)
  --yes, --force skip the overwrite prompt for existing files
  --dry-run      print what would happen; change and download nothing
  --from-source  clone the repo at TAG and `cargo build --release --locked`
                 instead of downloading a prebuilt archive (needs git + cargo)
  --help         show this help

Examples:
  curl -fsSL https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.sh | sh
  sh install.sh --version v0.9.0 --prefix ~/.local/bin --yes
  sh install.sh --from-source --dry-run
USAGE
}

log() { printf '%s\n' "$*"; }
err() { printf 'error: %s\n' "$*" >&2; }
die() { err "$1"; exit 1; }
dry_print() { log "[dry-run] $*"; }

while [ $# -gt 0 ]; do
  case "$1" in
    --version) VERSION="${2:-}"; [ -n "$VERSION" ] || die "--version needs TAG"; shift 2 ;;
    --version=*) VERSION="${1#--version=}"; [ -n "$VERSION" ] || die "--version needs TAG"; shift ;;
    --prefix) PREFIX="${2:-}"; [ -n "$PREFIX" ] || die "--prefix needs DIR"; shift 2 ;;
    --prefix=*) PREFIX="${1#--prefix=}"; [ -n "$PREFIX" ] || die "--prefix needs DIR"; shift ;;
    --yes|--force) YES=1; shift ;;
    --dry-run) DRY=1; shift ;;
    --from-source) FROM_SOURCE=1; shift ;;
    --help|-h) usage; exit 0 ;;
    *) die "unknown option '$1' (see --help)" ;;
  esac
done

# The default prefix derives from HOME; an explicit --prefix works without it.
if [ -z "${HOME:-}" ] && [ "$PREFIX" = "/.local/bin" ]; then
  die "HOME is unset; re-run with --prefix DIR"
fi

# Detect the release target triple from the release.yml matrix; anything else
# (incl. Windows shells) fails closed with a pointer to install.ps1.
OS="$(uname -s)"; ARCH="$(uname -m)"
case "$OS" in
  Linux) case "$ARCH" in
    x86_64) TARGET="x86_64-unknown-linux-gnu" ;;
    aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
    *) die "unsupported architecture '$ARCH' (see --help)" ;;
  esac ;;
  Darwin) case "$ARCH" in
    x86_64) TARGET="x86_64-apple-darwin" ;;
    arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
    *) die "unsupported architecture '$ARCH' (see --help)" ;;
  esac ;;
  MINGW*|MSYS*|CYGWIN*|Windows_NT) die "Windows shell detected — use install.ps1 instead: irm https://raw.githubusercontent.com/Malte-Dzierzon/shoya/main/install.ps1 | iex" ;;
  *) die "unsupported OS '$OS' (Linux and macOS only; Windows uses install.ps1)" ;;
esac

need() { command -v "$1" >/dev/null 2>&1 || die "missing: $1 — $2"; }

# Downloader (curl preferred, wget fallback) and checksum tool are required:
# without them nothing can be verified, so refuse instead of guessing.
if command -v curl >/dev/null 2>&1; then DL="curl";
elif command -v wget >/dev/null 2>&1; then DL="wget";
else die "missing: curl or wget — manual: apt/dnf/pacman/zypper/apk install curl | brew install curl"; fi
if command -v sha256sum >/dev/null 2>&1; then SHA256="sha256sum";
elif command -v shasum >/dev/null 2>&1; then SHA256="shasum -a 256";
else die "missing: sha256sum or shasum — manual: apt/dnf/pacman/zypper/apk install coreutils | brew install coreutils"; fi
need tar "manual: apt/dnf/pacman/zypper/apk install tar | brew install gnu-tar"

fetch() { # fetch URL DEST
  if [ "$DL" = "curl" ]; then curl -fsSL --proto '=https' -o "$2" "$1";
  else wget -q -O "$2" "$1"; fi
}
fetch_stdout() { # fetch_stdout URL
  if [ "$DL" = "curl" ]; then curl -fsSL --proto '=https' "$1";
  else wget -q -O - "$1"; fi
}

# Resolve `latest` via the GitHub API (tag_name of the latest release).
# Skipped for --dry-run: resolving would be a network call, and dry-run
# must change and download nothing (it prints `latest` unresolved).
if [ "$DRY" = 1 ]; then
  TAG="$VERSION"
elif [ "$VERSION" = "latest" ]; then
  API_JSON="$(fetch_stdout "https://api.github.com/repos/$REPO/releases/latest")" \
    || die "could not query the latest release (network or rate limit)"
  TAG="$(printf '%s' "$API_JSON" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  [ -n "$TAG" ] || die "could not parse the latest release tag from the GitHub API"
else
  TAG="$VERSION"
fi

if [ "$DRY" = 1 ]; then
  if [ "$FROM_SOURCE" = 1 ]; then
    dry_print "git clone --depth 1 --branch $TAG https://github.com/$REPO.git <tmp>"
    dry_print "(cd <tmp> && cargo build --release --locked)"
  else
    dry_print "download https://github.com/$REPO/releases/download/$TAG/shoya-$TARGET.tar.gz + .sha256"
    dry_print "verify checksum (fail closed on mismatch), extract, find shoya binary"
    dry_print "download https://raw.githubusercontent.com/$REPO/$TAG/sha"
  fi
  dry_print "install shoya + sha into $PREFIX (chmod +x)"
  dry_print "prune legacy Streamlit artifacts in $PREFIX (web_ui/, web-ui/, .shoya-tag) + provisioned copies"
  exit 0
fi

confirm_overwrite() { # confirm_overwrite DEST...
  if [ "$YES" = 1 ]; then return 0; fi
  for f in "$@"; do
    if [ -e "$f" ]; then
      printf "exists: %s — overwrite? [y/N] " "$f" >&2
      if [ -r /dev/tty ]; then read -r ans </dev/tty || ans=""; else ans=""; fi
      case "$ans" in y|Y|yes|YES) ;; *) die "aborted (re-run with --yes to overwrite)" ;; esac
    fi
  done
}

TMP="$(mktemp -d)" || die "could not create a temp dir"
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT INT TERM

if [ "$FROM_SOURCE" = 1 ]; then
  # Source mode: git + cargo are required (not optional) — they do the build.
  need git "manual: apt/dnf/pacman/zypper/apk install git | brew install git"
  need cargo "manual: https://rustup.rs (rustup-init) or apt/dnf/pacman/zypper/apk install rust cargo | brew install rust"
  log "cloning $REPO at $TAG"
  git clone --depth 1 --branch "$TAG" "https://github.com/$REPO.git" "$TMP/src" \
    || die "git clone failed for tag '$TAG'"
  log "building (cargo build --release --locked)"
  (cd "$TMP/src" && cargo build --release --locked) \
    || die "cargo build failed"
  BIN_SRC="$TMP/src/target/release/shoya"
  LAUNCHER_SRC="$TMP/src/sha"
  [ -x "$BIN_SRC" ] || die "build produced no shoya binary"
  [ -f "$LAUNCHER_SRC" ] || die "source tree has no sha launcher"
else
  ARCHIVE="shoya-$TARGET.tar.gz"
  BASE="https://github.com/$REPO/releases/download/$TAG"
  log "downloading $ARCHIVE ($TAG)"
  fetch "$BASE/$ARCHIVE" "$TMP/$ARCHIVE" \
    || die "download failed for $ARCHIVE (check the tag exists: $BASE)"
  # Fail closed: the checksum sidecar has no archive suffix; a missing or
  # malformed sidecar aborts the install — never install unverified binaries.
  fetch "$BASE/shoya-$TARGET.sha256" "$TMP/check.sha256" \
    || die "could not fetch the checksum for $ARCHIVE; refusing to install an unverified binary"
  EXPECTED="$(awk '{print $1}' "$TMP/check.sha256" | tr 'A-Z' 'a-z')"
  case "$EXPECTED" in
    *[!0-9a-f]*|"") die "malformed checksum file — refusing to install an unverified binary" ;;
  esac
  [ "${#EXPECTED}" = 64 ] || die "malformed checksum file — refusing to install an unverified binary"
  ACTUAL="$($SHA256 "$TMP/$ARCHIVE" | awk '{print $1}' | tr 'A-Z' 'a-z')"
  [ "$ACTUAL" = "$EXPECTED" ] || die "checksum mismatch — refusing to install (expected $EXPECTED, got $ACTUAL)"
  log "checksum ok"
  tar -xzf "$TMP/$ARCHIVE" -C "$TMP" || die "could not extract $ARCHIVE (is tar working?)"
  BIN_SRC="$(find "$TMP" -name shoya -type f | head -n 1)"
  [ -n "$BIN_SRC" ] || die "the downloaded archive did not contain a shoya binary"
  log "fetching the sha launcher at $TAG"
  fetch "https://raw.githubusercontent.com/$REPO/$TAG/sha" "$TMP/sha" \
    || die "could not fetch the sha launcher at tag '$TAG'"
  LAUNCHER_SRC="$TMP/sha"
fi

confirm_overwrite "$PREFIX/shoya" "$PREFIX/sha"
mkdir -p "$PREFIX" || die "could not create $PREFIX"
cp "$BIN_SRC" "$PREFIX/shoya" || die "could not write $PREFIX/shoya"
cp "$LAUNCHER_SRC" "$PREFIX/sha" || die "could not write $PREFIX/sha"
chmod +x "$PREFIX/shoya" "$PREFIX/sha"

# Prune pre-Item86 Streamlit leftovers (program-owned install artifacts only;
# user data under ~/.config/honya and bookshelf projects are never touched).
if [ -f "$PREFIX/web_ui/app.py" ] || [ -d "$PREFIX/web_ui/.venv" ]; then
  rm -rf "$PREFIX/web_ui" || die "could not remove legacy $PREFIX/web_ui"
  log "removed legacy: $PREFIX/web_ui"
fi
if [ -d "$PREFIX/web-ui/.venv" ]; then
  rm -rf "$PREFIX/web-ui" || die "could not remove legacy $PREFIX/web-ui"
  log "removed legacy: $PREFIX/web-ui"
fi
if [ -f "$PREFIX/.shoya-tag" ]; then
  rm -f "$PREFIX/.shoya-tag" || die "could not remove legacy $PREFIX/.shoya-tag"
  log "removed legacy: $PREFIX/.shoya-tag"
fi
DATA_ROOT="${XDG_DATA_HOME:-${HOME:-}/.local/share}/shoya"
if [ -d "$DATA_ROOT" ]; then
  for d in "$DATA_ROOT"/*/; do
    if [ -f "$d/web_ui/app.py" ] || [ -d "$d/web_ui/.venv" ]; then
      rm -rf "$d" || die "could not remove legacy $d"
      log "removed legacy: $d"
    fi
  done
fi

case ":$PATH:" in *":$PREFIX:"*) ;; *)
  err "note: $PREFIX is not on PATH — add: export PATH=\"$PREFIX:\$PATH\""; ;; esac
log "installed: $PREFIX/shoya + $PREFIX/sha ($TAG)"
