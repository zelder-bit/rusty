#!/usr/bin/env bash
# Check how Rusty gets on with other desktops.
#
#   tests/desktops/run.sh            every desktop
#   tests/desktops/run.sh kde mate   just these
#
# Each desktop gets a Docker container with its own file manager and terminal
# (Dockerfile), and check.sh runs in there. Your own desktop isn't touched.
# Tests target/debug/rusty, so run `cargo build` first; RUSTY=… picks another
# binary. It has to run on Ubuntu 26.04.
set -euo pipefail
cd "$(dirname "$0")/../.."

RUSTY="$(realpath "${RUSTY:-target/debug/rusty}")"
[ -x "$RUSTY" ] || { echo "No Rusty at $RUSTY; run 'cargo build' first." >&2; exit 1; }
[ $# -gt 0 ] || set -- xfce gnome kde cinnamon mate lxqt

failed=()
for desktop in "$@"; do
  image="rusty-desktop-$desktop"
  # shellcheck disable=SC2086  # DOCKER_BUILD_ARGS is a list of options
  { docker build -q ${DOCKER_BUILD_ARGS:-} --build-arg DESKTOP="$desktop" -t "$image" tests/desktops >/dev/null &&
    docker run --rm --init -v "$RUSTY:/rusty:ro" -v "$PWD:/src:ro" "$image" /src/tests/desktops/check.sh; } || failed+=("$desktop")
done
[ ${#failed[@]} = 0 ] || { echo "Not as expected on: ${failed[*]}" >&2; exit 1; }
