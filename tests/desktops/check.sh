#!/usr/bin/env bash
# Runs inside a container made by run.sh: checks Rusty on one desktop ($DESKTOP).
#
# Every check gets a new home folder, session bus and display. Checks that are
# known to fail are listed in known_failures; one of those passing is an error
# too, so the list can't go stale.
set -uo pipefail

SRC="$(cd "$(dirname "$0")/../.." && pwd)"
SELF="$SRC/tests/desktops/check.sh"

checks=(becomes_default show_in_folder show_in_folder_manager_first show_in_folder_rusty_first turning_off turning_off_after_choice turning_off_after_upgrade opens_terminal)

# All that differs per desktop.
known_failures=(show_in_folder_manager_first)
case "$DESKTOP" in
  xfce)
    export XDG_CURRENT_DESKTOP=XFCE
    manager=(thunar --daemon); folders=thunar.desktop; terminal=xfce4-terminal
    known_failures=() ;;
  gnome)
    export XDG_CURRENT_DESKTOP=ubuntu:GNOME
    manager=(nautilus --gapplication-service); folders=org.gnome.Nautilus.desktop; terminal=ptyxis
    checks+=(wayland_menu_entry)
    known_failures+=(wayland_menu_entry) ;;
  kde)
    export XDG_CURRENT_DESKTOP=KDE
    manager=(dolphin --daemon); folders=org.kde.dolphin.desktop; terminal=konsole
    choose_terminal() { printf '[General]\nTerminalApplication=%s\n' "$1" >~/.config/kdeglobals; }
    checks+=(opens_chosen_terminal wayland_menu_entry)
    known_failures+=(wayland_menu_entry) ;;
  cinnamon)
    export XDG_CURRENT_DESKTOP=X-Cinnamon
    manager=(nemo --no-default-window); folders=nemo.desktop; terminal=gnome-terminal
    choose_terminal() { gsettings set org.cinnamon.desktop.default-applications.terminal exec "$1"; }
    checks+=(opens_chosen_terminal) ;;
  mate) # Caja draws the desktop, so it runs from login to logout.
    export XDG_CURRENT_DESKTOP=MATE
    manager=(caja --no-default-window --force-desktop); folders=caja-folder-handler.desktop; terminal=mate-terminal
    choose_terminal() { gsettings set org.mate.applications-terminal exec "$1"; }
    checks+=(opens_chosen_terminal) ;;
  lxqt) # So does PCManFM-Qt.
    export XDG_CURRENT_DESKTOP=LXQt
    manager=(pcmanfm-qt --desktop); folders=pcmanfm-qt.desktop; terminal=qterminal ;;
  *) echo "DESKTOP isn't set to a known desktop" >&2; exit 2 ;;
esac

# ---------- helpers for the checks

# Wait up to $1 seconds for a command to succeed.
wait_for() {
  local tries=$(($1 * 5)); shift
  while ! "$@" >/dev/null 2>&1; do
    [ $((tries--)) -gt 0 ] || return 1
    sleep 0.2
  done
}

install_rusty() {
  mkdir -p ~/.local/bin ~/.local/share/applications ~/Zebra
  cp /rusty ~/.local/bin/rusty
  sed "s|@BIN@|$HOME/.local/bin/rusty|g" "$SRC/data/rusty.desktop.in" >~/.local/share/applications/rusty.desktop
  update-desktop-database ~/.local/share/applications
}

rusty() { ~/.local/bin/rusty "$@"; }
default_app() { gio mime inode/directory | sed -n '1s/.*: //p'; }
background() { "$@" >/dev/null 2>&1 & }

# The program that answers "Show in folder" now.
answers() {
  local pid
  pid="$(gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus \
    -m org.freedesktop.DBus.GetConnectionUnixProcessID org.freedesktop.FileManager1 2>/dev/null | grep -oE '[0-9]+,' | tr -d ,)"
  [ -n "$pid" ] && basename "$(tr '\0' '\n' <"/proc/$pid/cmdline" | head -n1)"
}
rusty_answers() { [ "$(answers)" = rusty ]; }

# The kind of window showing ~/Zebra, if there is one.
zebra_window() {
  local id
  id="$(xdotool search --onlyvisible --name Zebra 2>/dev/null | head -n1)"
  [ -n "$id" ] && xprop -id "$id" WM_CLASS | sed 's/.*= "\([^"]*\)".*/\1/'
}

# Ask to see ~/Zebra as a browser would, and expect Rusty.
expect_rusty_shows_folder() {
  gdbus call --session -d org.freedesktop.FileManager1 -o /org/freedesktop/FileManager1 \
    -m org.freedesktop.FileManager1.ShowFolders "['file://$HOME/Zebra']" "" >/dev/null || return 1
  wait_for 10 zebra_window || { echo "no window opened"; return 1; }
  echo "opened in $(zebra_window)"
  [ "$(zebra_window)" = rusty ]
}

# ---------- the checks: print what happened, return 0 if it's right

becomes_default() {
  rusty --set-default
  echo "folders open in $(default_app)"
  [ "$(default_app)" = rusty.desktop ]
}

# Nothing is running yet: the session bus has to start Rusty.
show_in_folder() {
  rusty --set-default
  pkill -x rusty; sleep 0.5
  expect_rusty_shows_folder
}

# The desktop's file manager was started before Rusty became the default.
show_in_folder_manager_first() {
  background "${manager[@]}"
  wait_for 5 answers
  rusty --set-default
  wait_for 3 rusty_answers
  expect_rusty_shows_folder
}

# Rusty was started first at login.
show_in_folder_rusty_first() {
  rusty --set-default
  wait_for 5 rusty_answers || { echo "Rusty never answered"; return 1; }
  background "${manager[@]}"
  sleep 3
  expect_rusty_shows_folder
}

# Off again: folders open in $1, and nothing of Rusty's is left behind.
expect_undone() {
  local after left
  rusty --unset-default
  after="$(default_app)"
  left="$(grep -rlis rusty ~/.config/mimeapps.list ~/.config/xfce4 ~/.config/autostart ~/.local/share/dbus-1 | xargs -r -n1 basename | xargs)"
  [ "$DESKTOP" = xfce ] || [ ! -e ~/.config/xfce4 ] || left="$left xfce4/"
  echo "folders open in ${after:-nothing}; left behind: ${left:-nothing}"
  [ "$after" = "$1" ] && [ -z "$left" ]
}

turning_off() {
  rusty --set-default
  expect_undone "$folders"
}

# The user had picked a file manager that isn't the desktop's own.
turning_off_after_choice() {
  printf '[Desktop Entry]\nType=Application\nName=Other\nExec=true %%U\nMimeType=inode/directory;\n' >~/.local/share/applications/other.desktop
  update-desktop-database ~/.local/share/applications
  gio mime inode/directory other.desktop >/dev/null
  if [ "$DESKTOP" = xfce ]; then mkdir -p ~/.config/xfce4; echo FileManager=pcmanfm >~/.config/xfce4/helpers.rc; fi
  rusty --set-default
  rusty --set-default
  expect_undone other.desktop || return 1
  [ "$DESKTOP" != xfce ] || grep -qx FileManager=pcmanfm ~/.config/xfce4/helpers.rc || { echo "XFCE's own setting didn't come back"; return 1; }
}

# Made the default by 0.3.6 or older, which replaced what was there before.
turning_off_after_upgrade() {
  rusty --set-default
  gio mime inode/directory rusty.desktop >/dev/null
  gio mime x-directory/normal rusty.desktop >/dev/null
  [ "$DESKTOP" != xfce ] || echo FileManager=rusty >~/.config/xfce4/helpers.rc
  expect_undone "$folders"
}

# "Open Terminal Here" in ~/Zebra.
terminal_here() {
  background rusty ~/Zebra
  wait_for 10 zebra_window || { echo "Rusty didn't open"; return 1; }
  gdbus call --session -d io.github.zelder_bit.Rusty -o /io/github/zelder_bit/Rusty/window/1 \
    -m org.gtk.Actions.Activate open-terminal '[]' '{}' >/dev/null
}

# A shell has to be running in the folder, and in the right terminal.
opens_terminal() {
  terminal_here || return 1
  wait_for 8 pgrep -f "$terminal" || { echo "$terminal didn't open"; return 1; }
  wait_for 8 shell_in_zebra || { echo "opened $terminal, but not in the folder"; return 1; }
  echo "opened $terminal in the folder"
}

# One that Rusty has never heard of, picked in the desktop's settings.
opens_chosen_terminal() {
  export GSETTINGS_BACKEND=keyfile
  mkdir -p ~/.config
  printf '#!/bin/sh\npwd >~/opened-in\n' >~/my-terminal
  chmod +x ~/my-terminal
  choose_terminal ~/my-terminal
  terminal_here || return 1
  wait_for 8 test -s ~/opened-in || { echo "the chosen terminal didn't open"; return 1; }
  echo "opened the chosen terminal in $(basename "$(cat ~/opened-in)")"
  [ "$(cat ~/opened-in)" = "$(realpath ~/Zebra)" ]
}

shell_in_zebra() {
  local pid
  for pid in $(pgrep -x 'sh|bash|dash'); do
    [ "$(readlink "/proc/$pid/cwd")" = "$(realpath ~/Zebra)" ] && return
  done
  return 1
}

# In a real Wayland session, the desktop has to find Rusty's menu entry from
# its window, or the dock shows a nameless icon.
wayland_menu_entry() {
  local entry log=~/compositor.log
  unset DISPLAY
  export XDG_SESSION_TYPE=wayland
  if [ "$DESKTOP" = gnome ]; then
    # GNOME Shell won't start without a system bus; an empty one will do.
    DBUS_SYSTEM_BUS_ADDRESS="$(dbus-daemon --session --fork --print-address)" \
      gnome-shell --headless --unsafe-mode --virtual-monitor 1280x720 --wayland-display wl-test >"$log" 2>&1 &
  else
    QT_LOGGING_RULES="kwin_scripting.debug=true;js.debug=true" \
      kwin_wayland --virtual --width 1280 --height 720 --socket wl-test >"$log" 2>&1 &
  fi
  wait_for 20 test -S "$XDG_RUNTIME_DIR/wl-test" || { echo "the session didn't start"; tail "$log"; return 1; }
  WAYLAND_DISPLAY=wl-test background rusty ~/Zebra
  wait_for 15 "${DESKTOP}_entry" || { echo "Rusty's window didn't appear"; tail "$log"; return 1; }
  entry="$("${DESKTOP}_entry")"
  echo "window belongs to $entry"
  case "$entry" in *.desktop) [ -e ~/.local/share/applications/"$entry" ] ;; *) false ;; esac
}

# GNOME names the app it matched, or "window:1" if there's none.
gnome_entry() {
  gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell/Introspect -m org.gnome.Shell.Introspect.GetWindows |
    grep Zebra | grep -oE "'app-id': <'[^']*'" | cut -d"'" -f4 | grep .
}

# KDE looks for a menu entry with exactly this name.
kde_entry() {
  echo 'for (const w of workspace.windowList()) if (w.caption.includes("Zebra")) print("entry=" + w.desktopFileName + ".desktop");' >~/list.js
  local id
  id="$(gdbus call --session -d org.kde.KWin -o /Scripting -m org.kde.kwin.Scripting.loadScript "$HOME/list.js" "list$RANDOM" | grep -oE '[0-9]+')" || return 1
  gdbus call --session -d org.kde.KWin -o "/Scripting/Script$id" -m org.kde.kwin.Script.run >/dev/null || return 1
  sleep 0.3
  grep -aoE 'entry=.*' ~/compositor.log | tail -n1 | cut -d= -f2 | grep .
}

# ---------- running them

if [ "${1:-}" = --one ]; then
  install_rusty
  "$2"
  exit
fi

status=0
echo "== $DESKTOP"
for check in "${checks[@]}"; do
  home="$(mktemp -d)"
  mkdir -m 700 "$home/run"
  # XDG_DATA_HOME: the session bus would look in the user's real home without it.
  out="$(HOME="$home" XDG_DATA_HOME="$home/.local/share" XDG_RUNTIME_DIR="$home/run" NO_AT_BRIDGE=1 GTK_A11Y=none \
    timeout 60 xvfb-run -a dbus-run-session -- "$SELF" --one "$check" 2>"$home/err")"
  code=$?
  known=no
  [[ " ${known_failures[*]} " = *" $check "* ]] && known=yes
  case "$code/$known" in
    0/no) word="ok        " ;;
    0/yes) word="NOW PASSES"; status=1; out="$out (take it off known_failures)" ;;
    */yes) word="known fail" ;;
    *) word="FAILED    "; status=1; out="$out"$'\n'"$(tail -n 15 "$home/err")" ;;
  esac
  echo "$word $check: $out"
done
exit $status
