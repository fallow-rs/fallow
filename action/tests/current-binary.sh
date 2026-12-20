#!/usr/bin/env bash
# Run from the repository root with the current build on PATH.
set -euo pipefail

# The Action can leave an empty scope in GITHUB_ENV. Each test must resolve
# its own scope and artifact directory from its inputs.
unset FALLOW_SCOPE_CHANGED_SINCE

work=$(mktemp -d)
export GITHUB_OUTPUT="$work/output" GITHUB_ENV="$work/env" RUNNER_TEMP="$work"
export INPUT_ROOT=tests/fixtures/basic-project INPUT_AUTO_CHANGED_SINCE=false
export INPUT_REPORT_ONLY=true INPUT_DRY_RUN=true
export INPUT_ARTIFACTS_DIR=".fallow-ci-test-$$"
trap 'rm -rf "$work" "$INPUT_ARTIFACTS_DIR"' EXIT

for INPUT_COMMAND in dead-code architecture duplication health audit '' fix; do
  export INPUT_COMMAND INPUT_CHANGED_SINCE=""
  if [ "$INPUT_COMMAND" = audit ]; then INPUT_CHANGED_SINCE=HEAD^; fi
  : > "$GITHUB_OUTPUT"
  bash action/scripts/analyze.sh
  file="$INPUT_ARTIFACTS_DIR/fallow-results.json"
  kind=${INPUT_COMMAND:-combined}
  jq -e --arg kind "$kind" '
    .kind == $kind and .protocol_version == 1 and .exit_code == 0 and
    .summary.total_findings == ([.summary.by_rule[]] | add // 0)
  ' "$file" >/dev/null
  grep -Fx "findings=$(jq .summary.total_findings "$file")" "$GITHUB_OUTPUT"
  GITHUB_STEP_SUMMARY="$work/${INPUT_COMMAND:-combined}.md" FALLOW_COMMAND="$INPUT_COMMAND" \
    FALLOW_RESULTS_FILE="$file" bash action/scripts/summary.sh
  test -s "$work/${INPUT_COMMAND:-combined}.md"
done

# The default gate counts warnings in the report without failing the job.
echo '{"rules":{"unused-export":"warn"}}' > "$work/rules.json"
INPUT_COMMAND=dead-code INPUT_ONLY_RULES=unused-export INPUT_CONFIG="$work/rules.json" \
  INPUT_REPORT_ONLY=false INPUT_FINDINGS_GATE=true bash action/scripts/analyze.sh
jq -e '.exit_code == 0 and .summary.total_findings > 0 and
  .summary.total_findings == (.findings | length) and
  all(.findings[]; .rule == "unused-export" and .severity == "warn")' "$file" >/dev/null
INPUT_COMMAND=dead-code INPUT_SKIP_RULES=unused-export bash action/scripts/analyze.sh
jq -e '.findings | length > 0 and all(.[]; .rule != "unused-export")' "$file" >/dev/null

printf '%s\n' '["src/orphan.ts","src/complex.ts","src/generated-extends/b.ts","src/copy1.ts"]' > "$work/files"
for kind in dead-code architecture duplication health combined; do
  fallow report --from "action/tests/fixtures/$kind.json" --changed-files "$work/files" \
    --format json --quiet > "$work/scoped"
  jq -e '._meta.scope.file_count == 4 and .summary.total_findings > 0 and
    .summary.total_findings == ([.summary.by_rule[]] | add // 0)' "$work/scoped" >/dev/null
  if [ "$kind" = duplication ]; then
    jq -e --slurpfile original action/tests/fixtures/duplication.json '
      .findings | length > 0 and all(.[]; . as $row | $original[0].findings | index($row) != null)
    ' "$work/scoped" >/dev/null
  fi
  fallow report --from "$work/scoped" --format github-summary --quiet > "$work/rendered"
  test -s "$work/rendered"
done

# A user can disable the default findings gate and require a nonempty analysis.
mkdir "$work/empty"
echo '{"name":"empty"}' > "$work/empty/package.json"
status=0
INPUT_ROOT="$work/empty" INPUT_COMMAND=duplication INPUT_REPORT_ONLY=false \
  INPUT_FINDINGS_GATE=false INPUT_FAIL_ON_EMPTY_ANALYSIS=true \
  bash action/scripts/analyze.sh || status=$?
test "$status" = 1
jq -e '.exit_code == 1 and .gate_outcomes["empty-analysis"].enforced' "$file" >/dev/null

# The default findings gate counts errors. Only promotion makes warnings fail.
for command in duplication ""; do
  for promote in false true; do
    status=0
    INPUT_COMMAND="$command" INPUT_ONLY_ANALYSES=duplication INPUT_ROOT=tests/fixtures/duplicate-code \
      INPUT_REPORT_ONLY=false INPUT_FINDINGS_GATE=true INPUT_FAIL_ON_FINDINGS="$promote" \
      bash action/scripts/analyze.sh || status=$?
    jq -e --argjson promote "$promote" --argjson code "$status" '
      .exit_code == $code and $code == (if $promote then 1 else 0 end) and
      (.gate_outcomes["duplication-findings"] |
        .enforced and (.observed > 0) == $promote)
    ' "$file" >/dev/null
  done
done

status=0
INPUT_COMMAND=duplication INPUT_ROOT=tests/fixtures/duplicate-code INPUT_ARGS="--threshold 0" \
  INPUT_REPORT_ONLY=false INPUT_FINDINGS_GATE=false bash action/scripts/analyze.sh || status=$?
test "$status" = 1
jq -e '.exit_code == 1 and .gate_outcomes["duplication-threshold"].enforced' "$file" >/dev/null

# Disabling the default findings gate must leave an explicit security gate active.
status=0
security_root=tests/fixtures/security-dangerous-html
INPUT_COMMAND=security INPUT_ROOT="$security_root" INPUT_REPORT_ONLY=false \
  INPUT_FAIL_ON_FINDINGS=true INPUT_ARGS="--candidates" \
  bash action/scripts/analyze.sh || status=$?
test "$status" = 1
jq -e '.exit_code == 1 and (.gate_outcomes["security-advisory"] |
  .status == "fail" and .enforced)' "$file" >/dev/null

status=0
INPUT_COMMAND=security INPUT_ROOT="$security_root" INPUT_REPORT_ONLY=false \
  INPUT_FINDINGS_GATE=false INPUT_SECURITY_GATE=new INPUT_ARGS="--candidates --diff-stdin" \
  bash action/scripts/analyze.sh <<'DIFF' || status=$?
diff --git a/src/component.tsx b/src/component.tsx
--- a/src/component.tsx
+++ b/src/component.tsx
@@ -2,0 +3,1 @@
+  return <div dangerouslySetInnerHTML={{ __html: props.html }} />;
DIFF
test "$status" = 8
jq -e '.exit_code == 8 and .gate_outcomes.security.enforced' "$file" >/dev/null

# A combined run can use a container that has only a health baseline.
cp -R tests/fixtures/complexity-project "$work/project"
baseline="$work/project/baseline.json"
fallow health --root "$work/project" --save-baseline "$baseline" \
  --format json --quiet --report-only >/dev/null
INPUT_COMMAND="" INPUT_ROOT="$work/project" INPUT_BASELINE="$baseline" \
  bash action/scripts/analyze.sh
jq -e '.baseline_staleness.health.matched_entries > 0' "$file" >/dev/null

# An audit of an event without a base commit. actions/checkout makes a clone
# of depth 1 and lets the branch track its remote, so the detected base is HEAD.
analyze="$PWD/action/scripts/analyze.sh"
origin="$work/origin"
git init -q -b main "$origin"
mkdir "$origin/src"
echo '{"name":"event","main":"src/index.ts"}' > "$origin/package.json"
echo 'console.log(1);' > "$origin/src/index.ts"
git -C "$origin" add .
git -C "$origin" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm first

# audit_event <clone depth> <event> <expected exit code> <expected changed files>
audit_event() {
  local depth=$1 event=$2 expected=$3 changed=$4 status=0
  rm -rf "$work/checkout"
  git init -q -b main "$work/checkout"
  git -C "$work/checkout" remote add origin "file://$origin"
  git -C "$work/checkout" fetch -q --depth="$depth" origin '+refs/heads/main:refs/remotes/origin/main'
  git -C "$work/checkout" checkout -q --force -B main refs/remotes/origin/main
  [ -z "${EVENT_FILE:-}" ] || echo "${EVENT_TEXT:-}" > "$work/checkout/$EVENT_FILE"
  (
    cd "$work/checkout"
    GITHUB_REF_TYPE="${REF_TYPE:-branch}" EVENT_NAME="$event" INPUT_COMMAND=audit INPUT_ROOT=. INPUT_CHANGED_SINCE="" \
      INPUT_AUTO_CHANGED_SINCE=true INPUT_ARTIFACTS_DIR=. bash "$analyze"
  ) > "$work/event.log" 2>&1 || status=$?
  if [ "$status" != "$expected" ]; then
    cat "$work/event.log"
    echo "audit on $event at depth $depth: exit $status, expected $expected"
    return 1
  fi
  jq -e --argjson changed "$changed" '.changed_files_count == $changed' \
    "$work/checkout/fallow-results.json" >/dev/null
  test -f "$work/checkout/fallow-stderr.log"
}

export INPUT_REPORT_ONLY=false
for event in push schedule workflow_dispatch; do
  for depth in 1 9; do
    audit_event "$depth" "$event" 0 0
    grep -F "::warning::Fallow audit checked nothing. The $event event has no base commit" "$work/event.log"
  done
done
INPUT_REPORT_ONLY=true audit_event 1 push 0 0
REF_TYPE=tag audit_event 1 push 2 0
# These events have a base, so a missing base still fails the step.
audit_event 1 pull_request 2 0
audit_event 1 merge_group 2 0
# An untracked source file is a change of the checkout.
EVENT_FILE=src/new.ts EVENT_TEXT='export const unused = 1;' audit_event 1 push 1 1
grep -F "checked only 1 uncommitted file(s)" "$work/event.log"
# A failure of the analysis keeps its exit code, and the step keeps its files.
EVENT_FILE=.fallowrc.json EVENT_TEXT='{,}' audit_event 1 push 2 null
