#!/usr/bin/env bash
# End-to-end check of the T8L cog chain on the simulated radio, no hardware:
#
#   cog-t8l-link --simulate --channels | cog-gamepad-map --profile e2e-t8l | cog-virtual-pad-out --dry-run
#
# Builds the three cogs (standalone crates, so they are not built by `cargo test -p`), runs the
# pipe for a few seconds, and fails unless mapped frames come out of the mapper under the test
# profile and XInput reports come out of the far end. Then runs the scope's own
# child-process transport test against the same binaries.
#
#   scripts/t8l-chain-e2e.sh              # about 2 s of streaming
#   T8L_E2E_SECONDS=5 scripts/t8l-chain-e2e.sh
#
# Why a script and not a test in cog-t8l-scope: the pipe exercises three cogs and no scope
# code, and the cogs are outside the workspace, so a scope test would have to run cargo
# inside cargo to build them. The scope's own transport is covered by
# crates/cog-t8l-scope/tests/process_chain.rs, which this script runs with the built cogs.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
SECS="${T8L_E2E_SECONDS:-2}"
MIN="${T8L_E2E_MIN_FRAMES:-20}"
TARGET="${T8L_E2E_TARGET:-$ROOT/.cargo-target/t8l-e2e}"
FIXTURES="$ROOT/crates/cog-t8l-scope/tests/fixtures"
PROFILE=e2e-t8l

fail() { echo; echo "T8L CHAIN E2E FAILED: $1"; exit 1; }

EXE=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) EXE=".exe" ;; esac

for c in t8l-link gamepad-map virtual-pad-out; do
  echo "=== build cog-$c"
  cargo build --locked --manifest-path "$ROOT/src/cogs/$c/Cargo.toml" --target-dir "$TARGET" \
    || fail "build cog-$c"
done
BIN="$TARGET/debug"
LINK="$BIN/cog-t8l-link$EXE"
MAP="$BIN/cog-gamepad-map$EXE"
VPAD="$BIN/cog-virtual-pad-out$EXE"
for b in "$LINK" "$MAP" "$VPAD"; do [ -x "$b" ] || fail "missing $b"; done

OUT="$(mktemp -d)"
trap 'rm -rf "$OUT"' EXIT
echo "=== pipe for ${SECS}s (logs in $OUT until exit)"
{
  "$LINK" --simulate --channels 2>"$OUT/link.err" &
  lp=$!
  sleep "$SECS"
  kill "$lp" 2>/dev/null
  wait "$lp" 2>/dev/null
} \
  | "$MAP" --profile "$PROFILE" --profiles-dir "$FIXTURES" 2>"$OUT/map.err" \
  | tee "$OUT/mapped.jsonl" \
  | "$VPAD" --dry-run >"$OUT/pad.jsonl" 2>"$OUT/pad.err"
rc=("${PIPESTATUS[@]}")
echo "exit codes: link-group=${rc[0]} map=${rc[1]} tee=${rc[2]} pad=${rc[3]}"

show() { echo "--- $1"; head -c 600 "$OUT/$1"; }
[ "${rc[1]}" -eq 0 ] || { show map.err; fail "cog-gamepad-map exited ${rc[1]}"; }
[ "${rc[3]}" -eq 0 ] || { show pad.err; fail "cog-virtual-pad-out exited ${rc[3]}"; }

mapped="$(grep -cF "\"profile\":\"$PROFILE\"" "$OUT/mapped.jsonl")"
schema_ok="$(grep -cF '"schema":"gamepad.mapped.v1"' "$OUT/mapped.jsonl")"
reports="$(grep -cF '"event":"report"' "$OUT/pad.jsonl")"
ended="$(grep -F '"event":"ended"' "$OUT/pad.jsonl" | tail -1)"
frames="$(printf '%s' "$ended" | grep -o '"frames":[0-9]*' | head -1 | cut -d: -f2)"
refused="$(printf '%s' "$ended" | grep -o '"refused":[0-9]*' | head -1 | cut -d: -f2)"
echo "mapped frames under $PROFILE: $mapped (schema ok: $schema_ok)"
echo "reports out of cog-virtual-pad-out: $reports; its summary: $ended"
echo "a mapped frame:  $(sed -n 10p "$OUT/mapped.jsonl")"
echo "an XInput report: $(grep -F '"event":"report"' "$OUT/pad.jsonl" | sed -n 10p)"

[ "$mapped" -ge "$MIN" ] || { show map.err; show link.err; fail "only $mapped mapped frames under $PROFILE (need $MIN)"; }
[ "$schema_ok" -ge "$MIN" ] || fail "mapped lines do not carry the gamepad.mapped.v1 schema"
[ "$reports" -ge "$MIN" ] || { show pad.err; fail "only $reports XInput reports at the far end (need $MIN)"; }
[ -n "$ended" ] || fail "cog-virtual-pad-out printed no ended summary"
[ "${frames:-0}" -ge "$MIN" ] || fail "cog-virtual-pad-out accepted only ${frames:-0} frames (need $MIN)"
[ "${refused:-1}" -eq 0 ] || fail "cog-virtual-pad-out refused $refused frames"
echo "pipe: ok"

echo "=== scope transport test against the same binaries"
COG_T8L_SCOPE_COGS_DIR="$BIN" cargo test --locked -p cog-t8l-scope --test process_chain -- --ignored --test-threads=1 \
  || fail "cog-t8l-scope process_chain test"

echo
echo "T8L CHAIN E2E PASSED"
