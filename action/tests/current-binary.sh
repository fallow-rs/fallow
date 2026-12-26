#!/usr/bin/env bash
# Run from the repository root with the current build on PATH.
set -euo pipefail

# The Action can leave an empty scope or artifact manifest in GITHUB_ENV.
# Each test must resolve its own scope and artifact directory from its inputs.
unset FALLOW_SCOPE_CHANGED_SINCE FALLOW_ACTION_ARTIFACTS_MANIFEST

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

# A parse error must fail the gate on any argument line.
mkdir -p "$work/broken/src"
echo '{"name":"broken","main":"src/index.ts"}' > "$work/broken/package.json"
echo 'export const x = ;' > "$work/broken/src/index.ts"
for args in "--no-cache" "--no-cache --fail-on-parse-error" $'--no-cache\n--fail-on-parse-error'; do
  expected=1
  if [ "$args" = "--no-cache" ]; then expected=0; fi
  rc=0
  INPUT_COMMAND=dead-code INPUT_ROOT="$work/broken" INPUT_REPORT_ONLY=false INPUT_ARGS="$args" \
    bash action/scripts/analyze.sh || rc=$?
  test "$rc" = "$expected"
  jq -e --argjson expected "$expected" '.exit_code == $expected' "$file" >/dev/null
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
  analyses=duplication
  if [ -n "$command" ]; then analyses=""; fi
  for promote in false true; do
    status=0
    INPUT_COMMAND="$command" INPUT_ONLY_ANALYSES="$analyses" INPUT_ROOT=tests/fixtures/duplicate-code \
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

# The run without a command has no coverage flags, but it uses the inputs. The
# map comes from another checkout, so it matches only with the coverage root.
jq -n '{start: {line: 1, column: 45}, end: {line: 15, column: 1}} as $body
  | "/other/checkout/src/complex.ts" as $path | {($path): {path: $path,
    statementMap: {"0": $body, "1": $body}, s: {"0": 1, "1": 0}, branchMap: {}, b: {}, f: {"0": 1},
    fnMap: {"0": {name: "classify", line: 1, loc: $body,
      decl: {start: {line: 1, column: 16}, end: {line: 1, column: 24}}}}}}' > "$work/project/coverage.json"
export INPUT_COMMAND="" INPUT_ROOT="$work/project"
bash action/scripts/analyze.sh
jq -e '[.. | .coverage_source? // empty] | unique == ["estimated"]' "$file" >/dev/null
INPUT_COVERAGE=coverage.json INPUT_COVERAGE_ROOT=/other/checkout bash action/scripts/analyze.sh
jq -e '[.. | .coverage_source? // empty] | unique == ["istanbul"]' "$file" >/dev/null
status=0
INPUT_COVERAGE=missing.json bash action/scripts/analyze.sh || status=$?
test "$status" = 2
jq -e '.exit_code == 2 and (.message | contains("missing.json"))' "$file" >/dev/null
export INPUT_ROOT=tests/fixtures/basic-project

# An audit of an event without a base commit. actions/checkout makes a clone
# of depth 1 and lets the branch track its remote, so the detected base is HEAD.
analyze="$PWD/action/scripts/analyze.sh"
origin="$work/origin"
git init -q -b main "$origin"
mkdir "$origin/src"
echo '{"name":"event","main":"src/index.ts"}' > "$origin/package.json"
echo '{"rules":{"unused-file":"error"}}' > "$origin/.fallowrc.json"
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
# The skipped verdict does not hide a requested file that Fallow could not write.
(
  target=/dev/full
  if [ ! -c "$target" ]; then
    # macOS has no /dev/full. Fallow can open the file but cannot replace it.
    mkdir "$work/readonly"
    target="$work/readonly/report.json"
    touch "$target"
    chmod 555 "$work/readonly"
    trap 'chmod 755 "$work/readonly"' EXIT
  fi
  INPUT_ARGS="--json-file $target" audit_event 1 push 2 0
  grep -F "Error: failed to write $target for --json-file" "$work/event.log"
)
# These events have a base, so a missing base still fails the step.
audit_event 1 pull_request 2 0
audit_event 1 merge_group 2 0
# An untracked source file is a change of the checkout.
EVENT_FILE=src/new.ts EVENT_TEXT='export const unused = 1;' audit_event 1 push 1 1
grep -F "checked only 1 uncommitted file(s)" "$work/event.log"
# A failure of the analysis keeps its exit code, and the step keeps its files.
EVENT_FILE=.fallowrc.json EVENT_TEXT='{,}' audit_event 1 push 2 null

# Consecutive Action audit steps in one checkout must not count earlier Action
# output artifacts as changed files, while keeping untracked user files and
# tracked modifications counted.
scope_script="$PWD/action/scripts/scope.sh"
summary_script="$PWD/action/scripts/summary.sh"

run_action_audit_step() {
  local checkout=$1 env_file=$2 runner_tmp=$3 log_file=$4
  shift 4
  local out_file="$runner_tmp/step-output" summary_file="$runner_tmp/step-summary.md"
  : > "$out_file"
  : > "$summary_file"
  local -a env_exports=()
  load_github_env() {
    env_exports=()
    if [ -s "$env_file" ]; then
      while IFS= read -r line; do
        [ -n "$line" ] && env_exports+=("$line")
      done < "$env_file"
    fi
  }

  load_github_env
  (
    cd "$checkout"
    env -u FALLOW_ACTION_ARTIFACTS_MANIFEST ${env_exports[@]+"${env_exports[@]}"} \
      GITHUB_ENV="$env_file" GITHUB_OUTPUT="$out_file" GITHUB_STEP_SUMMARY="$summary_file" \
      RUNNER_TEMP="$runner_tmp" GITHUB_WORKSPACE="$checkout" \
      INPUT_ROOT=. INPUT_AUTO_CHANGED_SINCE=false INPUT_COMMAND=audit INPUT_DIFF_FILE="" \
      "$@" bash "$scope_script"
  ) >> "$log_file" 2>&1

  load_github_env
  (
    cd "$checkout"
    env -u FALLOW_ACTION_ARTIFACTS_MANIFEST ${env_exports[@]+"${env_exports[@]}"} \
      GITHUB_ENV="$env_file" GITHUB_OUTPUT="$out_file" GITHUB_STEP_SUMMARY="$summary_file" \
      RUNNER_TEMP="$runner_tmp" GITHUB_WORKSPACE="$checkout" \
      INPUT_ROOT=. INPUT_AUTO_CHANGED_SINCE=false INPUT_COMMAND=audit \
      INPUT_REPORT_ONLY=true INPUT_FINDINGS_GATE=true \
      INPUT_ONLY_ANALYSES=dead-code,architecture,health,duplication \
      FALLOW_DIFF_FILE="" \
      "$@" bash "$analyze"
  ) >> "$log_file" 2>&1

  load_github_env
  local results_file changed_since artifacts_dir
  results_file=$(grep '^results=' "$out_file" | tail -1 | cut -d= -f2-)
  changed_since=$(grep '^changed_since=' "$out_file" | tail -1 | cut -d= -f2-)
  artifacts_dir=$(grep '^FALLOW_ARTIFACTS_DIR=' "$env_file" | tail -1 | cut -d= -f2-)
  [ -n "$artifacts_dir" ] || artifacts_dir=.
  (
    cd "$checkout"
    env -u FALLOW_ACTION_ARTIFACTS_MANIFEST ${env_exports[@]+"${env_exports[@]}"} \
      GITHUB_ENV="$env_file" GITHUB_OUTPUT="$out_file" GITHUB_STEP_SUMMARY="$summary_file" \
      RUNNER_TEMP="$runner_tmp" GITHUB_WORKSPACE="$checkout" \
      FALLOW_COMMAND=audit CHANGED_SINCE="$changed_since" INPUT_ROOT=. \
      FALLOW_RESULTS_FILE="$results_file" \
      FALLOW_SCOPED_RESULTS_FILE="$artifacts_dir/fallow-results-scoped.json" \
      FALLOW_CHANGED_FILES_FILE="$artifacts_dir/fallow-changed-files.json" \
      bash "$summary_script"
  ) >> "$log_file" 2>&1
}

# Repeat zero-diff audit with default artifacts-dir (`.`).
repeat_zero="$work/repeat-zero"
repeat_zero_tmp="$work/repeat-zero-tmp"
mkdir -p "$repeat_zero/src" "$repeat_zero_tmp"
: > "$repeat_zero_tmp/env"
git init -q -b main "$repeat_zero"
echo '{"name":"repeat-zero","main":"src/index.ts"}' > "$repeat_zero/package.json"
echo 'export const used = 1; console.log(used);' > "$repeat_zero/src/index.ts"
git -C "$repeat_zero" add .
git -C "$repeat_zero" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm base

for run_n in 1 2; do
  run_action_audit_step "$repeat_zero" "$repeat_zero_tmp/env" "$repeat_zero_tmp" "$repeat_zero_tmp/run${run_n}.log" \
    INPUT_CHANGED_SINCE=HEAD INPUT_FORMAT=json INPUT_ARTIFACTS_DIR=.
  jq -e '.changed_files_count == 0 and .verdict == "pass" and .exit_code == 0' \
    "$repeat_zero/fallow-results.json" >/dev/null
  grep -Fq "::warning::Fallow audit compared no changed files against HEAD, so its pass verdict checked nothing." \
    "$repeat_zero_tmp/run${run_n}.log"
  test -f "$repeat_zero/fallow-results-scoped.json"
  test -f "$repeat_zero/fallow-stderr.log"
  git -C "$repeat_zero" diff --quiet HEAD
done

# Repeat 1-file real source change across three distinct artifact directories.
repeat_real="$work/repeat-real"
repeat_real_tmp="$work/repeat-real-tmp"
mkdir -p "$repeat_real/src" "$repeat_real_tmp"
: > "$repeat_real_tmp/env"
git init -q -b main "$repeat_real"
echo '{"name":"repeat-real","main":"src/index.ts"}' > "$repeat_real/package.json"
echo 'export const used = 1; console.log(used);' > "$repeat_real/src/index.ts"
echo '{"tracked":true}' > "$repeat_real/fallow-results.json"
git -C "$repeat_real" add .
git -C "$repeat_real" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm base
echo 'export const orphan = 2;' > "$repeat_real/src/orphan.ts"
git -C "$repeat_real" add src/orphan.ts
git -C "$repeat_real" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm orphan

for step in 1 2 3; do
  run_action_audit_step "$repeat_real" "$repeat_real_tmp/env" "$repeat_real_tmp" "$repeat_real_tmp/step${step}.log" \
    INPUT_CHANGED_SINCE="HEAD~1" INPUT_FORMAT=sarif INPUT_ARTIFACTS_DIR=".reports/step${step}"
  jq -e '.changed_files_count == 1 and .verdict == "warn" and .summary.by_rule["unused-file"] == 1' \
    "$repeat_real/.reports/step${step}/fallow-results.json" >/dev/null
  test -f "$repeat_real/.reports/step${step}/fallow-results.sarif"
done
# Earlier step outputs stay intact on disk.
for step in 1 2 3; do
  test -f "$repeat_real/.reports/step${step}/fallow-results.json"
  test -f "$repeat_real/.reports/step${step}/fallow-results-scoped.json"
  test -f "$repeat_real/.reports/step${step}/fallow-stderr.log"
done
git -C "$repeat_real" diff --quiet HEAD

# Untracked user files and tracked edits stay counted alongside Action artifacts.
mkdir -p "$repeat_real/.reports/manual" "$repeat_real/.reports/step4"
echo 'export const extra = 3;' > "$repeat_real/src/untracked.ts"
echo '{"note":true}' > "$repeat_real/.reports/step1/user-note.json"
echo '{"manual":true}' > "$repeat_real/.reports/manual/fallow-results.json"
echo '{"manualSarif":true}' > "$repeat_real/.reports/step4/fallow-results.sarif"
echo '{"tracked":false}' > "$repeat_real/fallow-results.json"
run_action_audit_step "$repeat_real" "$repeat_real_tmp/env" "$repeat_real_tmp" "$repeat_real_tmp/step4.log" \
  INPUT_CHANGED_SINCE="HEAD~1" INPUT_FORMAT=json INPUT_ARTIFACTS_DIR=".reports/step4"
jq -e '.changed_files_count == 6' "$repeat_real/.reports/step4/fallow-results.json" >/dev/null
test -f "$repeat_real/.reports/step4/fallow-results.sarif"
grep -Fq '{"manualSarif":true}' "$repeat_real/.reports/step4/fallow-results.sarif"
! grep -Eq '^sarif=' "$repeat_real_tmp/step-output"

# Nested root SARIF rebasing: Action SARIF URIs resolve to checkout files while
# standalone CLI SARIF keeps analysis-root-relative URIs.
nested_repo="$work/nested-repo"
nested_app="$nested_repo/nested/my app"
mkdir -p "$nested_app/src"
cat > "$nested_app/package.json" <<'JSON'
{"name":"nested-app","main":"src/index.ts"}
JSON
cat > "$nested_app/src/index.ts" <<'TS'
import { first } from "./copy a";
import { second } from "./copy b";
export const total = first([]) + second([]);
TS
cat > "$nested_app/src/orphan file.ts" <<'TS'
export const orphanValue = 1;
TS
cat > "$nested_app/src/branch-100%25.ts" <<'TS'
export const literalPercent = 1;
TS
cat > "$nested_app/src/branch-100%.ts" <<'TS'
export const singlePercent = 1;
TS
cat > "$nested_app/src/copy a.ts" <<'TS'
export function first(items: number[]): number {
  let total = 0;
  if (items[0] > 0) total += items[0] * 1;
  if (items[1] > 1) total += items[1] * 2;
  if (items[2] > 2) total += items[2] * 3;
  if (items[3] > 3) total += items[3] * 4;
  if (items[4] > 4) total += items[4] * 5;
  if (items[5] > 5) total += items[5] * 6;
  if (items[6] > 6) total += items[6] * 7;
  if (items[7] > 7) total += items[7] * 8;
  if (items[8] > 8) total += items[8] * 9;
  if (items[9] > 9) total += items[9] * 10;
  if (items[10] > 10) total += items[10] * 11;
  if (items[11] > 11) total += items[11] * 12;
  if (items[12] > 12) total += items[12] * 13;
  if (items[13] > 13) total += items[13] * 14;
  if (items[14] > 14) total += items[14] * 15;
  if (items[15] > 15) total += items[15] * 16;
  if (items[16] > 16) total += items[16] * 17;
  if (items[17] > 17) total += items[17] * 18;
  if (items[18] > 18) total += items[18] * 19;
  if (items[19] > 19) total += items[19] * 20;
  if (items[20] > 20) total += items[20] * 21;
  if (items[21] > 21) total += items[21] * 22;
  return total;
}
TS
sed 's/export function first/export function second/' "$nested_app/src/copy a.ts" > "$nested_app/src/copy b.ts"
git -C "$nested_repo" init -q -b main
git -C "$nested_repo" add .
git -C "$nested_repo" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm init

# Standalone CLI keeps analysis-root-relative URIs.
cli_sarif="$work/standalone.sarif"
fallow dead-code --root "$nested_app" --quiet --no-cache --report-only --format sarif > "$cli_sarif"
jq -e '
  .runs[0].results | length > 0 and all(.[];
    (.locations[0].physicalLocation.artifactLocation.uri | startswith("src/")))
' "$cli_sarif" >/dev/null

# Action SARIF rebases locations and relatedLocations onto the checkout root.
for cmd in dead-code duplication health ''; do
  key=${cmd:-combined}
  (
    cd "$nested_repo"
    GITHUB_WORKSPACE="$nested_repo" INPUT_COMMAND="$cmd" INPUT_ROOT="nested/my app" \
      INPUT_FORMAT=sarif INPUT_AUTO_CHANGED_SINCE=false INPUT_REPORT_ONLY=true \
      INPUT_ARTIFACTS_DIR=".fallow-nested-$key" FALLOW_ARTIFACTS_DIR=".fallow-nested-$key" bash "$analyze"
  )
  sarif="$nested_repo/.fallow-nested-$key/fallow-results.sarif"
  node -e '
    const fs = require("node:fs");
    const path = require("node:path");
    const [repo, sarifFile] = process.argv.slice(1);
    const doc = JSON.parse(fs.readFileSync(sarifFile, "utf8"));
    const uris = [];
    for (const run of doc.runs) {
      for (const result of run.results || []) {
        for (const loc of result.locations || []) {
          const u = loc?.physicalLocation?.artifactLocation?.uri;
          if (u) uris.push(u);
        }
        for (const loc of result.relatedLocations || []) {
          const u = loc?.physicalLocation?.artifactLocation?.uri;
          if (u) uris.push(u);
        }
      }
    }
    if (uris.length === 0) throw new Error("no URIs in " + sarifFile);
    for (const uri of uris) {
      if (!uri.startsWith("nested/my%20app/")) {
        throw new Error("URI missing nested prefix: " + uri);
      }
      const decoded = decodeURIComponent(new URL(uri, "https://example.invalid/").pathname.slice(1));
      if (!fs.statSync(path.join(repo, decoded)).isFile()) {
        throw new Error("missing checkout file for " + uri + " (" + decoded + ")");
      }
    }
  ' "$nested_repo" "$sarif"
done

# Clean duplication-only combined run writes a non-empty SARIF runs array.
clean_dupes="$work/clean-dupes"
mkdir -p "$clean_dupes/src"
echo '{"name":"clean-dupes","main":"src/index.ts"}' > "$clean_dupes/package.json"
echo 'export const ok = 1;' > "$clean_dupes/src/index.ts"
: > "$GITHUB_OUTPUT"
INPUT_COMMAND="" INPUT_ONLY_ANALYSES=duplication INPUT_ROOT="$clean_dupes" \
  INPUT_FORMAT=sarif INPUT_AUTO_CHANGED_SINCE=false INPUT_REPORT_ONLY=true \
  INPUT_ARTIFACTS_DIR=".fallow-clean-dupes-$$" bash action/scripts/analyze.sh
jq -e '
  .version == "2.1.0"
  and (.runs | length == 1)
  and .runs[0].automationDetails.id == "fallow/duplication/"
  and (.runs[0].results | length == 0)
' ".fallow-clean-dupes-$$/fallow-results.sarif" >/dev/null
grep -Fx "sarif=.fallow-clean-dupes-$$/fallow-results.sarif" "$GITHUB_OUTPUT"
rm -rf ".fallow-clean-dupes-$$"

# A config change can add findings in unchanged files. Only the config names the
# baseline here, so the run must read its key from `fallow config show`.
drift="$work/config-drift"
mkdir -p "$drift/src"
git init -q -b main "$drift"
drift_commit() {
  git -C "$drift" add .
  git -C "$drift" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm "$1"
}
echo '{"name":"config-drift","main":"src/index.ts"}' > "$drift/package.json"
echo 'export const used = 1; console.log(used);' > "$drift/src/index.ts"
echo 'export const orphan = 2;' > "$drift/src/orphan.ts"
echo '{"rules":{"unused-file":"off"}}' > "$drift/.fallowrc.json"
fallow dead-code --root "$drift" --save-baseline "$drift/baseline.json" --quiet > /dev/null
analyze_script="$PWD/action/scripts/analyze.sh"
for expected in deadCode:1 health:0; do
  jq -n --arg key "${expected%:*}" '{baselines: {($key): "baseline.json"}, rules: {"unused-file": "off"}}' \
    > "$drift/.fallowrc.json"
  drift_commit "base with ${expected%:*}"
  base=$(git -C "$drift" rev-parse HEAD)
  jq '.rules["unused-file"] = "error"' "$drift/.fallowrc.json" > "$work/config" && mv "$work/config" "$drift/.fallowrc.json"
  drift_commit "enable the rule"
  status=0
  (
    cd "$drift"
    INPUT_ROOT=. INPUT_COMMAND=dead-code INPUT_FORMAT=json INPUT_ARTIFACTS_DIR=.artifacts \
      INPUT_REPORT_ONLY=false INPUT_FINDINGS_GATE=true INPUT_AUTO_CHANGED_SINCE=true \
      EVENT_NAME=pull_request PR_BASE_SHA="$base" bash "$analyze_script"
  ) > "$work/drift.log" 2>&1 || status=$?
  test "$status" = "${expected#*:}"
  jq -e --argjson count "${expected#*:}" '.summary.total_findings == $count' "$drift/.artifacts/fallow-results.json" > /dev/null
  rm -rf "$drift/.artifacts"
done

# Issue #7350: real-binary end-to-end verification of resolved config comparison
# across extends, symlinks, repository markers, hidden rule state, rule packs,
# and unchanged-config cases.
scope_script="$PWD/action/scripts/scope.sh"
check_real_config_drift() {
  local name=$1 expected=$2 root=$3 cfg=$4
  local repo="$work/drift-7350-$name"
  rm -rf "$repo"
  mkdir -p "$repo"
  git init -q -b main "$repo"
  (
    cd "$repo"
    eval "$5"
    git add -A
    git -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm base
    eval "$6"
    git add -A
    git -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -qm change
    . "$scope_script"
    res=$(changed_fallow_config HEAD~1 "$root" "$cfg" "")
    if [ "$expected" = "changed" ]; then
      test -n "$res" || { echo "FAIL ($name): expected changed config, got empty" >&2; exit 1; }
    else
      test -z "$res" || { echo "FAIL ($name): expected unchanged config, got '$res'" >&2; exit 1; }
    fi
  )
}

# 1. Reproduction: changed file loaded through extends.
check_real_config_drift "extends-target" changed . "" \
  'mkdir -p config src; echo "{\"name\":\"a\"}" > package.json; echo "{\"extends\":\"./config/base.json\"}" > .fallowrc.json; echo "{\"rules\":{\"unused-file\":\"off\"}}" > config/base.json' \
  'echo "{\"rules\":{\"unused-file\":\"error\"}}" > config/base.json'

# 2. Link in root retargeted to a directory with another config.
check_real_config_drift "root-symlink" changed app "" \
  'mkdir -p dir-a dir-b; echo "{\"rules\":{\"unused-file\":\"off\"}}" > dir-a/.fallowrc.json; echo "{\"rules\":{\"unused-file\":\"error\"}}" > dir-b/.fallowrc.json; ln -s dir-a app' \
  'rm app; ln -s dir-b app'

# 3. Repository marker (.hg) added between root and parent config.
check_real_config_drift "vcs-marker" changed pkg/app "" \
  'mkdir -p pkg/app; echo "{\"rules\":{\"unused-file\":\"off\"}}" > .fallowrc.json' \
  'mkdir -p pkg/.hg; touch pkg/.hg/placeholder'

# 4. Two links in a path where only the second link changes.
check_real_config_drift "two-links-second-changes" changed . "" \
  'mkdir -p real-a real-b; echo "{\"rules\":{\"unused-file\":\"off\"}}" > real-a/base.json; echo "{\"rules\":{\"unused-file\":\"error\"}}" > real-b/base.json; ln -s real-a l2; ln -s l2 l1; echo "{\"extends\":\"./l1/base.json\"}" > .fallowrc.json' \
  'rm l2; ln -s real-b l2'

# 5. Removing explicit "unused-class-member": "warn" under typeAware.
check_real_config_drift "removed-explicit-class-member" changed . "" \
  'mkdir -p config; echo "{\"extends\":\"./config/base.json\"}" > .fallowrc.json; echo "{\"typeAware\":{\"enabled\":true},\"rules\":{\"unused-class-member\":\"warn\"}}" > config/base.json' \
  'echo "{\"typeAware\":{\"enabled\":true}}" > config/base.json'

# 6. Changed rule pack file, and unchanged rule pack file stays scoped.
check_real_config_drift "changed-rule-pack" changed . "" \
  'mkdir -p packs; echo "{\"rulePacks\":[\"packs/p.json\"]}" > .fallowrc.json; echo "{\"version\":1,\"name\":\"p\",\"rules\":[{\"id\":\"r1\",\"message\":\"m1\",\"kind\":\"banned-import\",\"specifiers\":[\"legacy\"]}]}" > packs/p.json' \
  'echo "{\"version\":1,\"name\":\"p\",\"rules\":[{\"id\":\"r1\",\"message\":\"m1\",\"severity\":\"error\",\"kind\":\"banned-import\",\"specifiers\":[\"legacy\"]}]}" > packs/p.json'

check_real_config_drift "unchanged-rule-pack" unchanged . "" \
  'mkdir -p packs src; echo "{\"rulePacks\":[\"packs/p.json\"]}" > .fallowrc.json; echo "{\"version\":1,\"name\":\"p\",\"rules\":[{\"id\":\"r1\",\"message\":\"m1\",\"kind\":\"banned-import\",\"specifiers\":[\"legacy\"]}]}" > packs/p.json; echo "export const a = 1;" > src/a.ts' \
  'echo "export const a = 2;" > src/a.ts'

# 7. Base config that does not load.
check_real_config_drift "broken-base-config" changed . "" \
  'echo "{not-valid-json" > .fallowrc.json' \
  'echo "{}" > .fallowrc.json'

# 8. Source change keeps automatic scope.
check_real_config_drift "source-change" unchanged . "" \
  'mkdir -p src; echo "{}" > .fallowrc.json; echo "export const a = 1;" > src/a.ts' \
  'echo "export const a = 2;" > src/a.ts'

# 9. Comment in a config keeps automatic scope.
check_real_config_drift "comment-only" unchanged . "" \
  'echo "{\"rules\":{\"unused-file\":\"error\"}}" > .fallowrc.jsonc' \
  'printf "// comment\n{\"rules\":{\"unused-file\":\"error\"}}\n" > .fallowrc.jsonc'

# 10. Changed config of another package keeps automatic scope.
check_real_config_drift "other-package-config" unchanged pkg/a "" \
  'mkdir -p pkg/a pkg/b; echo "{}" > pkg/a/.fallowrc.json; echo "{}" > pkg/b/.fallowrc.json' \
  'echo "{\"rules\":{\"unused-file\":\"off\"}}" > pkg/b/.fallowrc.json'
