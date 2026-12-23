#!/usr/bin/env bash
# Install Rusty.
#
#   ./install.sh                  install for the current user (~/.local)
#   ./install.sh --set-default    ...and make it the default file manager
#   sudo PREFIX=/usr/local ./install.sh   system-wide install
#   ./install.sh --uninstall      remove it again (folders go back to your previous file manager)
#
# Run from a git checkout or a source tarball, it builds Rusty with cargo.
# Run from a release download (which has a prebuilt `rusty` next to it), it
# installs that binary. Run on its own, e.g.
#   curl -fsSL https://raw.githubusercontent.com/zelder-bit/rusty/main/install.sh | bash
# it downloads the latest release first. Rusty updates itself the same way.
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/rusty"
APPS="$PREFIX/share/applications"
HELPERS="$PREFIX/share/xfce4/helpers"
ICONS="$PREFIX/share/icons/hicolor"
REPO="zelder-bit/rusty"
SELF="${BASH_SOURCE[0]:-}"
HERE=""
[ -n "$SELF" ] && [ -f "$SELF" ] && HERE="$(cd "$(dirname "$SELF")" && pwd)"
SET_DEFAULT=0
UNINSTALL=0

for arg in "$@"; do
  case "$arg" in
    --set-default) SET_DEFAULT=1 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) echo "Usage: install.sh [--set-default | --uninstall]   (PREFIX=… to change where)"; exit 0 ;;
    *) echo "Unknown option: $arg" >&2; exit 1 ;;
  esac
done

refresh_icon_cache() {
  # GTK trusts an existing icon-theme.cache, even an old one, so an icon added
  # after the cache was built can't be found by name (menus, panel launchers).
  # Rebuild a cache that is already there; don't create one where there's none.
  if [ -f "$ICONS/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q -f -t "$ICONS" 2>/dev/null || rm -f "$ICONS/icon-theme.cache"
  fi
}

if [ "$UNINSTALL" = 1 ]; then
  # Hand folders back to the previous file manager first, while the binary still exists.
  # Other apps' file dialogs too: they'd stop opening without the binary.
  # Both are settings of the user, so under sudo they're undone as that user.
  as_user() {
    if [ "$(id -u)" = 0 ] && [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
      local run
      run="/run/user/$(id -u "$SUDO_USER")"
      sudo -u "$SUDO_USER" -H env XDG_RUNTIME_DIR="$run" DBUS_SESSION_BUS_ADDRESS="unix:path=$run/bus" "$@"
    else
      "$@"
    fi
  }
  [ -x "$BIN" ] && as_user "$BIN" --unset-default || true
  [ -x "$BIN" ] && as_user "$BIN" --unset-file-dialogs || true
  rm -f "$BIN" "$APPS/rusty.desktop" "$HELPERS/rusty.desktop" "$ICONS/scalable/apps/rusty.svg"
  refresh_icon_cache
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true
  echo "Rusty removed. Your settings remain in ~/.config/rusty."
  exit 0
fi

# ---- no sources here: fetch the latest release and run its install.sh
fetch_and_install() {
  command -v curl >/dev/null || { echo "curl is needed to download Rusty." >&2; exit 1; }
  local json tag ver asset bin_url sum_url src_url top
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  local tmp="$TMP"
  json="$(curl -fsSL -H "Accept: application/vnd.github+json" "https://api.github.com/repos/$REPO/releases/latest" || true)"
  # Pull a "key": "value" string out of the API's JSON without needing jq.
  field() { printf '%s\n' "$json" | grep -o "\"$1\": *\"[^\"]*\"" | sed 's/.*"\([^"]*\)"$/\1/' || true; }
  tag="$(field tag_name | head -n1)"
  if [ -z "$tag" ]; then
    echo "No release found; installing the latest development version."
    src_url="https://github.com/$REPO/archive/refs/heads/main.tar.gz"
  else
    ver="${tag#v}"
    asset="rusty-$ver-$(uname -m)-linux.tar.gz"
    bin_url="$(field browser_download_url | grep "/$asset\$" | head -n1 || true)"
    sum_url="$(field browser_download_url | grep "/$asset.sha256\$" | head -n1 || true)"
    src_url="$(field tarball_url | head -n1)"
  fi
  if [ -n "${bin_url:-}" ] && [ -n "${sum_url:-}" ]; then
    echo "Downloading Rusty $ver…"
    curl -fsSL -o "$tmp/rusty.tar.gz" "$bin_url"
    curl -fsSL -o "$tmp/rusty.tar.gz.sha256" "$sum_url"
    if [ "$(sha256sum "$tmp/rusty.tar.gz" | cut -d' ' -f1)" != "$(cut -d' ' -f1 "$tmp/rusty.tar.gz.sha256")" ]; then
      echo "The download didn't match its checksum; nothing was installed." >&2
      exit 1
    fi
  else
    echo "Downloading the Rusty ${ver:-development} source (no prebuilt binary for $(uname -m))…"
    curl -fsSL -o "$tmp/rusty.tar.gz" "$src_url"
  fi
  mkdir "$tmp/src"
  tar -xzf "$tmp/rusty.tar.gz" -C "$tmp/src"
  top="$(dirname "$(find "$tmp/src" -mindepth 2 -maxdepth 2 -name install.sh | head -n1)")"
  [ -f "$top/install.sh" ] || { echo "The download has no install.sh." >&2; exit 1; }
  ( cd "$top" && CARGO_TARGET_DIR="$tmp/target" bash ./install.sh "$@" )
}

if [ -z "$HERE" ] || { [ ! -f "$HERE/Cargo.toml" ] && [ ! -f "$HERE/rusty" ]; }; then
  fetch_and_install "$@"
  exit 0
fi

if [ -f "$HERE/Cargo.toml" ]; then
  # ---- build from source
  # Apps started from the menu (the in-app updater) may lack ~/.cargo/bin.
  [ -d "$HOME/.cargo/bin" ] && PATH="$HOME/.cargo/bin:$PATH"
  if ! command -v cargo >/dev/null; then
    echo "Rust is needed to build Rusty. Install it from https://rustup.rs or your package manager." >&2
    exit 1
  fi
  if ! pkg-config --atleast-version=4.8 gtk4 2>/dev/null; then
    cat >&2 <<'MSG'
GTK 4.8 or newer (development files) is needed:
  Debian / Ubuntu / Mint / Xubuntu:  sudo apt install libgtk-4-dev build-essential pkg-config
  Fedora:                            sudo dnf install gtk4-devel gcc pkg-config
  Arch / Manjaro / EndeavourOS:      sudo pacman -S gtk4 base-devel
  openSUSE:                          sudo zypper install gtk4-devel gcc pkg-config
For Trash and network places, also install gvfs (most desktops have it already).
MSG
    exit 1
  fi
  echo "Building (release)…"
  ( cd "$HERE" && cargo build --release --locked 2>/dev/null || cargo build --release )
  BUILT="${CARGO_TARGET_DIR:-$HERE/target}/release/rusty"
else
  # ---- prebuilt binary from a release download
  BUILT="$HERE/rusty"
  if ! "$BUILT" --version >/dev/null 2>&1; then
    cat >&2 <<'MSG'
The prebuilt Rusty doesn't run here; it needs GTK 4.8 or newer:
  Debian / Ubuntu / Mint / Xubuntu:  sudo apt install libgtk-4-1
  Fedora:                            sudo dnf install gtk4
  Arch / Manjaro / EndeavourOS:      sudo pacman -S gtk4
Or build it from source: git clone https://github.com/zelder-bit/rusty && cd rusty && ./install.sh
MSG
    exit 1
  fi
fi

# ---- install
mkdir -p "$(dirname "$BIN")" "$APPS" "$HELPERS" "$ICONS/scalable/apps"
install -m 644 "$HERE/data/icons/rusty.svg" "$ICONS/scalable/apps/rusty.svg"
refresh_icon_cache
install -m 755 "$BUILT" "$BIN"
sed "s|@BIN@|$BIN|g" "$HERE/data/rusty.desktop.in" > "$APPS/rusty.desktop"
sed "s|@BIN@|$BIN|g" "$HERE/data/rusty-helper.desktop.in" > "$HELPERS/rusty.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true

echo "Installed $BIN"
case ":${XDG_CURRENT_DESKTOP:-}:" in
  *:XFCE:*) echo "Rusty now appears in Settings > Default Applications > Utilities > File Manager." ;;
esac

if [ "$SET_DEFAULT" = 1 ]; then
  "$BIN" --set-default && echo "Rusty is now your default file manager."
else
  echo "Run 'rusty --set-default' (or use Personalize > 'Make Rusty my default file manager') to make it the default."
fi
