# One desktop's own file manager and terminal, plus what Rusty needs to run.
# Built by run.sh, for example with DESKTOP=mate.
FROM ubuntu:26.04
ARG DESKTOP
ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
RUN set -eu; \
    case "$DESKTOP" in \
      xfce)     own="thunar xfce4-terminal exo-utils" ;; \
      gnome)    own="nautilus ptyxis xdg-terminal-exec gnome-session-common gnome-shell" ;; \
      kde)      own="dolphin konsole plasma-workspace-data kwin-wayland" ;; \
      cinnamon) own="nemo gnome-terminal" ;; \
      mate)     own="caja mate-terminal" ;; \
      lxqt)     own="pcmanfm-qt qterminal" ;; \
      *) echo "unknown desktop: $DESKTOP" >&2; exit 1 ;; \
    esac; \
    apt-get update -qq; \
    apt-get install -y -qq --no-install-recommends \
      adwaita-icon-theme dbus-daemon desktop-file-utils gvfs libglib2.0-bin libgtk-4-1 procps x11-utils xauth xdotool xvfb $own >/dev/null; \
    rm -rf /var/lib/apt/lists/*; \
    # Only Debian and Ubuntu have this one, and it would hide a terminal that \
    # Rusty can't find on Fedora or Arch. \
    rm -f /usr/bin/x-terminal-emulator; \
    # Ptyxis starts shells through systemd, which isn't running here. \
    printf '#!/bin/sh\nwhile [ "${1#-}" != "$1" ]; do shift; done\nexec "$@"\n' >/usr/bin/systemd-run; \
    chmod +x /usr/bin/systemd-run; \
    # KWin's file capability stops it starting in a container; a copy has none. \
    if [ -e /usr/bin/kwin_wayland ]; then cp /usr/bin/kwin_wayland /tmp/k; mv /tmp/k /usr/bin/kwin_wayland; fi
RUN useradd --create-home tester
USER tester
ENV DESKTOP=$DESKTOP
