#!/bin/sh
# The click sweep on a Mac: real mouse clicks on every button of every panel, and a list of the ones whose click
# didn't arrive (crates/phosphor/src/app/click_probe.rs). The clicks do nothing in the program: it takes them away
# again once it has seen where they landed.
# Usage: scripts/click-sweep.sh <Phosphor binary> [window|full|menus]
#   full   in macOS full screen, reaching the top row from the top edge of the screen, where macOS slides its
#          title bar over the window
#   menus  no mouse: opens every right-click menu and menu button by code and names the menus that would vanish
#          on a click inside them
# SWEEP_ARGS="--quick welcome" adds bench options (a window to sweep; with PHOSPHOR_BENCH_PROBE_TABS=none).
# Needs cliclick (brew install cliclick) and Accessibility for the terminal (or remote login) it runs from. It moves
# the real mouse: run it on a Mac nobody is working at. Fails (exit 1) on any click that didn't arrive.
BIN="$1"
MODE="${2:-window}"
DIR=$(mktemp -d)
export PHOSPHOR_BENCH_PROBE="$DIR" PHOSPHOR_NO_UPDATE_CHECK=1 PHOSPHOR_NO_NETWORK_SEARCH=1 PHOSPHOR_PROFILE=clicksweep
[ "$MODE" = full ] && export PHOSPHOR_BENCH_PROBE_FULLSCREEN=1
[ "$MODE" = menus ] && export PHOSPHOR_BENCH_PROBE_MODE=menus
# shellcheck disable=SC2086
"$BIN" --bench 2 $SWEEP_ARGS > "$DIR/out.log" 2>&1 &
APP=$!
# Before every click: is Phosphor's own window under that point? (Never a click into another program or a question
# from macOS: the sweep ends there.)
HERE=$(cd "$(dirname "$0")" && pwd)
mkfifo "$DIR/ask" "$DIR/answer"
osascript -l JavaScript "$HERE/window-under.js" $APP "$DIR/ask" "$DIR/answer" 2>"$DIR/under.log" &
exec 3>"$DIR/ask" 4<"$DIR/answer"
ours() {
  echo "$1 $2" >&3
  under=
  read -r under <&4
  [ "$under" = ok ] && return 0
  echo "PROBE_ERROR stopped before a click: ${under:-no answer} is over the window at $1,$2" >> "$DIR/report.txt"
  kill -KILL $APP 2>/dev/null
  return 1
}
# Somebody at the mouse (the pointer isn't where the sweep left it): the sweep ends, the screen is theirs.
at=
nobody() {
  [ -z "$at" ] && return 0
  now=$(cliclick p | tr -d '[:space:]')
  dx=$((${now%,*} - ${at%,*})); dy=$((${now#*,} - ${at#*,}))
  [ "${dx#-}" -le 3 ] && [ "${dy#-}" -le 3 ] && return 0
  echo "PROBE_ERROR stopped: somebody moved the mouse ($at, now $now)" >> "$DIR/report.txt"
  kill -KILL $APP 2>/dev/null
  return 1
}
n=1
idle=0
while [ ! -f "$DIR/done" ] && kill -0 $APP 2>/dev/null; do
  if [ -f "$DIR/next-$n" ] && read -r kind x y < "$DIR/next-$n" && [ -n "$y" ]; then
    case "$kind" in
      move) nobody && cliclick "m:$x,$y" w:80 && at="$x,$y" || break ;;
      # (And a moment before cliclick ends: what a program sends right before it ends can get lost on the way. One
      # release in eight never came, and the sweep blamed Phosphor or "somebody at the mouse": 2026-12-29.)
      # (Held a moment, as a hand does: pressed and let go within one frame, a drag handle sees nothing.)
      click) nobody && ours "$x" "$y" || break; cliclick "dd:$x,$y" w:70 "du:$x,$y" w:80; at="$x,$y" ;;
    esac
    rm -f "$DIR/next-$n"
    : > "$DIR/ack-$n"
    n=$((n + 1))
    idle=0
  else
    sleep 0.02
    idle=$((idle + 1))
    # Nothing asked for ten seconds: another program came to the front and took the screen (a full-screen window
    # then isn't drawn, and the sweep in it stands still). Back to the front with it.
    if [ "$idle" -ge 500 ]; then
      osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $APP) to true" >/dev/null 2>&1
      idle=0
    fi
  fi
done
# (Out of the way, then the run ends by itself; a run that hangs is ended.)
exec 3>&- 4<&-
cliclick m:600,500 2>/dev/null
( sleep 25; kill $APP 2>/dev/null ) &
wait $APP 2>/dev/null
grep '^PROBE' "$DIR/report.txt" 2>/dev/null
if grep -q '^PROBE_DONE' "$DIR/report.txt" 2>/dev/null && ! grep -qE '^PROBE_(MISS|OTHER|ERROR|MENU )' "$DIR/report.txt"; then
  rm -rf "$DIR"; exit 0
fi
echo "click sweep: not clean (report, pictures and log in $DIR)" >&2
exit 1
