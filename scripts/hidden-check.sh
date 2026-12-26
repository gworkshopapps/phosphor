#!/bin/bash
# Does Phosphor still do what it's told while its window is out of sight? (Mac)
#
#   scripts/hidden-check.sh [path/to/phosphor]      default: dist/Phosphor.app's program
#
# Runs the program in its own profile with no output window open, minimizes it, then presses column 1 by OSC (what a
# controller, a cue or the phone remote would do): it must play while the window is still away. Prints HIDDEN_CHECK ok,
# or HIDDEN_CHECK FAILED and why (exit 1).
#
# Why: up to 0.5.90 everything that comes from outside waited until the window came back (2026-12-26). Every release
# runs this.

BIN="${1:-dist/Phosphor.app/Contents/MacOS/phosphor}"
[ -x "$BIN" ] || { echo "HIDDEN_CHECK not run: no program at $BIN"; exit 2; }
PORT=8000
if lsof -nP -iUDP:$PORT >/dev/null 2>&1; then echo "HIDDEN_CHECK not run: another program listens on port $PORT"; exit 2; fi

LOG="$(mktemp -t phosphor-hidden-check)"
PROFILE="hiddencheck$$"
PHOSPHOR_LOCAL_ONLY=1 PHOSPHOR_NO_UPDATE_CHECK=1 PHOSPHOR_NO_NETWORK_SEARCH=1 PHOSPHOR_PROFILE="$PROFILE" PHOSPHOR_BENCH_MINIMIZE=4 "$BIN" --bench 25 >"$LOG" 2>&1 &
PID=$!
disown 2>/dev/null || true
finish() {
    kill "$PID" 2>/dev/null
    rm -rf "$HOME/Library/Application Support/Phosphor-Profile-$PROFILE"
    rm -f "$LOG"
}
fail() { echo "HIDDEN_CHECK FAILED: $1"; tail -5 "$LOG"; finish; exit 1; }

for _ in $(seq 1 60); do grep -q "^MINIMIZED" "$LOG" && break; sleep 0.5; done
grep -q "^MINIMIZED" "$LOG" || fail "the window was never minimized"
sleep 3
# /phosphor/column/1 pressed and let go.
printf '/phosphor/column/1\0\0,f\0\0\077\200\0\0' >"/dev/udp/127.0.0.1/$PORT"
sleep 0.2
printf '/phosphor/column/1\0\0,f\0\0\0\0\0\0' >"/dev/udp/127.0.0.1/$PORT"
for _ in $(seq 1 10); do
    grep -q "column 1 played" "$LOG" && { echo "HIDDEN_CHECK ok (a command from outside ran with the window minimized)"; finish; exit 0; }
    kill -0 "$PID" 2>/dev/null || fail "the program ended"
    sleep 0.5
done
fail "minimized, a command from outside did nothing for 5 s"
