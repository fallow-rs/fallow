#!/bin/sh
# Run oxlint and oxfmt --check only when the commit touches a JS or TS file
# inside one of the lintable scopes, so that a pure Rust commit stays fast.
# The `lint:js` script in package.json holds the scope list. The helper reads
# it from there, and fails when the format scripts hold a different list.
#
# With --all, the hook checks every file in the scopes. The pre-push hook uses
# it, because a rebase applies resolved conflicts without the pre-commit hook.
set -e

if ! command -v node >/dev/null 2>&1; then
  sh "${0%/*}/hook-not-run.sh" || :
  exit 0
fi

if [ "$1" != "--all" ]; then
  # A pipe hides an error of its first command, so git runs alone.
  staged=$(git diff --cached --name-only --diff-filter=ACMR)
  changed=$(printf '%s\n' "$staged" | node scripts/js-lint-scopes.mjs --filter-staged)
  if [ -z "$changed" ]; then
    sh "${0%/*}/hook-not-run.sh" || :
    exit 0
  fi
fi

if [ ! -d node_modules ]; then
  echo "js-lint: node_modules is missing; skipping oxlint and oxfmt (CI still enforces them). Run: pnpm install" >&2
  sh "${0%/*}/hook-not-run.sh" || :
  exit 0
fi

# The two checks are independent, so they run at the same time. The format
# result goes to a file, because lines of both checks can mix on one stream.
# `node --run` starts a package.json script faster than npm.
report=$(mktemp "${TMPDIR:-/tmp}/fallow-js-fmt-XXXXXX")
format=
trap '[ -z "$format" ] || kill "$format" 2>/dev/null || :; rm -f "$report"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
node --run fmt:js:check >"$report" 2>&1 &
format=$!
status=0
node --run lint:js || status=$?
wait "$format" || status=$?
format=
cat "$report"
exit "$status"
