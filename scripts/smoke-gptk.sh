#!/bin/sh
# Live smoke test against a real Wine runtime (default: Apple GPTK).
# Uses a throwaway CROSSREVERSE_HOME so your real bottles are untouched.
# Usage: scripts/smoke-gptk.sh [runtime-path]
set -eu
RT="${1:-/Applications/Game Porting Toolkit.app}"
BIN="$(cd "$(dirname "$0")/.." && pwd)/target/debug/crossreverse"
export CROSSREVERSE_HOME="${CROSSREVERSE_HOME:-$(mktemp -d -t crossreverse-smoke)}"
export CROSSREVERSE_NO_DISCOVERY=1
echo "== data dir: $CROSSREVERSE_HOME"
cargo build -q -p crossreverse-cli
"$BIN" runtime add live "$RT"
"$BIN" runtime list
time "$BIN" bottle create smoke --template win10_64 --dll "mscoree,mshtml=" --description "smoke test"
"$BIN" bottle info smoke
"$BIN" run --dry-run cmd /c ver
echo "== cmd /c ver:"
"$BIN" run cmd /c ver
echo "== registry Windows version:"
"$BIN" run reg query "HKLM\\Software\\Microsoft\\Windows NT\\CurrentVersion" /v CurrentBuildNumber
"$BIN" quit --wait
ls "$CROSSREVERSE_HOME/Bottles/smoke"
echo "== OK"
