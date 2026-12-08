#!/usr/bin/env bash
# Build and install Rusty.
#
#   ./install.sh                  build + install for the current user (~/.local)
#   ./install.sh --set-default    ...and make it the default file manager
#   sudo PREFIX=/usr/local ./install.sh   system-wide install
#   ./install.sh --uninstall      remove it again (restores Thunar as default)
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/rusty"
APPS="$PREFIX/share/applications"
HELPERS="$PREFIX/share/xfce4/helpers"
ICONS="$PREFIX/share/icons/hicolor"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SET_DEFAULT=0
UNINSTALL=0

for arg in "$@"; do
  case "$arg" in
    --set-default) SET_DEFAULT=1 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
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
  # Hand folders back to Thunar first, while the binary still exists.
  [ -x "$BIN" ] && "$BIN" --unset-default || true
  rm -f "$BIN" "$APPS/rusty.desktop" "$HELPERS/rusty.desktop" "$ICONS/scalable/apps/rusty.svg"
  refresh_icon_cache
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true
  echo "Rusty removed. Your settings remain in ~/.config/rusty."
  exit 0
fi

# ---- dependencies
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
For Trash and network places, also install gvfs (XFCE usually has it already).
MSG
  exit 1
fi

# ---- build
echo "Building (release)…"
( cd "$HERE" && cargo build --release --locked 2>/dev/null || cargo build --release )

# ---- install
mkdir -p "$(dirname "$BIN")" "$APPS" "$HELPERS" "$ICONS/scalable/apps"
install -m 644 "$HERE/data/icons/rusty.svg" "$ICONS/scalable/apps/rusty.svg"
refresh_icon_cache
install -m 755 "${CARGO_TARGET_DIR:-$HERE/target}/release/rusty" "$BIN"
sed "s|@BIN@|$BIN|g" "$HERE/data/rusty.desktop.in" > "$APPS/rusty.desktop"
sed "s|@BIN@|$BIN|g" "$HERE/data/rusty-helper.desktop.in" > "$HELPERS/rusty.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true

echo "Installed $BIN"
echo "Rusty now appears in Settings > Default Applications > Utilities > File Manager."

if [ "$SET_DEFAULT" = 1 ]; then
  "$BIN" --set-default && echo "Rusty is now your default file manager."
else
  echo "Run './install.sh --set-default' (or use Personalize > 'Make Rusty my default file manager') to make it the default."
fi
