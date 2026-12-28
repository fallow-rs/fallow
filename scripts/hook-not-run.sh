#!/bin/sh
# Tell the gate ledger that a hook step did not run its check, for example
# because a tool is missing or no staged file is in scope. The step still
# passes. hk.pkl sets GATE_NOT_RUN to a free path for each step, and
# scripts/gate-log.sh removes the folder. Without hk, this script does nothing.
[ -z "${GATE_NOT_RUN:-}" ] || mkdir "$GATE_NOT_RUN" 2>/dev/null
exit 0
