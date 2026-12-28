#!/bin/sh
# Run a command and add its receipt to the local gate log. The gate gets the
# name `run/<command>`. scripts/gate-receipts.mjs prints it.
# See docs/development/quality-gates.md#gate-receipts.
#
# Usage: sh scripts/gate-run.sh <command> [<argument>...]
# The exit status is the status of the command. The log stays on this machine,
# but do not put a secret in an argument.
if [ "$#" -eq 0 ]; then
  echo "usage: gate-run.sh <command> [<argument>...]" >&2
  exit 2
fi
log="${0%/*}/gate-log.sh"
# A hook script makes this folder when it does not run its check.
export GATE_NOT_RUN="${TMPDIR:-/tmp}/fallow-gate-$$"

state=$(sh "$log" --state </dev/null)
"$@"
status=$?
gate=$(printf 'run/%s' "$*" | tr '\t\r\n' '   ')
printf '%s\n' "$state" | sh "$log" "$gate" "$status" "$GATE_NOT_RUN" --state-on-stdin
exit "$status"
