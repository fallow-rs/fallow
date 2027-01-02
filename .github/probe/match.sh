#!/usr/bin/env bash
# Run the profile match check of the build job on the first cargo log.
set -euo pipefail
[ -n "${PGO_PROFILE:-}" ] || exit 0
log=probe-out/first.log
[ -f "$log" ] || log=probe-out/one.log
host="$(rustc -vV | sed -n 's/^host: //p')"
profdata="$(rustc --print sysroot)/lib/rustlib/${host}/bin/llvm-profdata"
functions="$("$profdata" show "$PGO_PROFILE" | sed -n 's/^Total functions: //p')"
node .github/scripts/pgo-profile-match.mjs --log "$log" --functions "$functions" | tee probe-out/match.txt
grep -c 'hash mismatch' "$log" > probe-out/hash-mismatch.txt || true
