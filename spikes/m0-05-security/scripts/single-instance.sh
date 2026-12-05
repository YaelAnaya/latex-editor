#!/bin/bash
# Launches the spike app twice and checks single-instance hand-off and the
# Project Folder lock against another process. Prints PROBE lines.
set -u
cd "$(dirname "$0")/.."
APP=./target/release/spike-m0-05
LOCKHOLDER=./target/release/lockholder
TMP=$(mktemp -d)
P="$TMP/Tésis con espacios"
mkdir -p "$P"
LOCKS="$HOME/Library/Application Support/dev.latex-editor.spike-m0-05/locks"

# 1. Second launch hands its argv to the first and exits.
SPIKE_EXIT_ON_SECOND=1 "$APP" --project "$P" > "$TMP/a.log" 2>&1 &
A=$!
sleep 3
start=$(perl -MTime::HiRes=time -e 'printf "%.0f", time*1000')
"$APP" --open "$P/main.tex" > "$TMP/b.log" 2>&1
b_code=$?
end=$(perl -MTime::HiRes=time -e 'printf "%.0f", time*1000')
for _ in $(seq 1 50); do kill -0 $A 2>/dev/null || break; sleep 0.1; done
a_alive=$(kill -0 $A 2>/dev/null && echo yes || echo no)
kill $A 2>/dev/null
echo "PROBE first instance: $(grep -h 'first-instance\|project-lock' "$TMP/a.log" | tr '\n' ' ')"
echo "PROBE second launch exited with $b_code after $((end - start)) ms; printed: $(tr '\n' ' ' < "$TMP/b.log")"
echo "PROBE first instance received: $(grep -h 'second-instance' "$TMP/a.log")"
echo "PROBE first instance still running after hand-off (test mode exits on it): $a_alive"

# 2. Another process holds the Project Folder lock (e.g. another copy of the app).
"$LOCKHOLDER" "$LOCKS" "$P" > "$TMP/h.log" &
H=$!
sleep 1
"$APP" --project "$P" > "$TMP/c.log" 2>&1 &
C=$!
sleep 3
echo "PROBE with the lock held elsewhere: $(grep -h 'project-lock' "$TMP/c.log")"
kill $C $H 2>/dev/null
wait 2>/dev/null
rm -rf "$TMP"
