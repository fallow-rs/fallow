#!/usr/bin/env bash
set -eo pipefail

# shellcheck source=check-inputs.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/check-inputs.sh"

# shellcheck source=artifacts.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/artifacts.sh"
# shellcheck source=workflow-command.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/workflow-command.sh"
artifact_path() {
  local filename=$1
  if [ "$ARTIFACTS_DIR" = "." ]; then
    printf '%s\n' "$filename"
  else
    printf '%s/%s\n' "$ARTIFACTS_DIR" "$filename"
  fi
}

# Shared scope helpers: replay_stderr_as_debug, contains_ascii_control,
# fallow_scope_validate_artifacts_dir and fallow_scope_main.
# shellcheck source=scope.sh
. "$(dirname "${BASH_SOURCE[0]}")/scope.sh"
# Print one `name<<delimiter` block for `$GITHUB_OUTPUT`. The delimiter is
# random, so no value can end the block early.
write_delimited_output() {
  local name=$1 value=$2 delimiter
  delimiter="fallow_output_$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"
  printf '%s<<%s\n%s\n%s\n' "$name" "$delimiter" "$value" "$delimiter"
}

validate_action_scalars() {
  local changed_since="${INPUT_CHANGED_SINCE:-}"
  local diff_file="${FALLOW_DIFF_FILE:-}"
  local baseline="${INPUT_BASELINE:-}"

  resolve_auto_changed_since
  if [ -z "$changed_since" ] && [ -n "$RESOLVED_AUTO_CHANGED_SINCE" ]; then
    changed_since="$RESOLVED_AUTO_CHANGED_SINCE"
  fi

  validate_changed_since_value "$changed_since" || exit 2
  if contains_ascii_control "$diff_file"; then
    printf '%s\n' "::error::diff-file must not contain ASCII control characters"
    exit 2
  fi
  if contains_ascii_control "$baseline"; then
    printf '%s\n' "::error::baseline must not contain ASCII control characters"
    exit 2
  fi
}
validate_action_scalars
if [ -z "${FALLOW_SCOPE_CHANGED_SINCE+set}" ]; then
  fallow_scope_main
fi
INPUT_CHANGED_SINCE="${FALLOW_SCOPE_CHANGED_SINCE:-}"
# FALLOW_SCOPE_CHANGED_SINCE comes from $GITHUB_ENV, which the mutation step
# can reach, so validate it again before passing it to git or fallow.
validate_changed_since_value "$INPUT_CHANGED_SINCE" || exit 2
# The step env sets FALLOW_DIFF_FILE from the diff-file input, which hides the
# scope diff of $GITHUB_ENV. The scope step removes a stale scope diff before
# it runs, so the file exists only when that step made it for this job.
SCOPE_DIFF_FILE="$(fallow_scope_dir)/pr.diff"
if [ -z "${FALLOW_DIFF_FILE:-}" ] && [ -n "$INPUT_CHANGED_SINCE" ] && [ -s "$SCOPE_DIFF_FILE" ]; then
  FALLOW_DIFF_FILE="$SCOPE_DIFF_FILE"
fi
# The analysis covers the whole project, and only the mutation run and the
# review use the scope diff.
if [ "${FALLOW_SCOPE_WHOLE_PROJECT:-}" = true ]; then
  FALLOW_DIFF_FILE=""
fi
if [ -n "${FALLOW_DIFF_FILE:-}" ]; then
  export FALLOW_DIFF_FILE
fi

# --- Resolve artifact paths ---

# The value comes from $GITHUB_ENV, which the mutation step can reach, so it
# is validated again here.
ARTIFACTS_DIR="${FALLOW_ARTIFACTS_DIR:-.}"
fallow_scope_validate_artifacts_dir "$ARTIFACTS_DIR" || exit 2
if [ -n "${FALLOW_ACTION_ARTIFACTS_MANIFEST:-}" ] && \
   ! valid_action_artifacts_manifest "$FALLOW_ACTION_ARTIFACTS_MANIFEST"; then
  echo "::error::Invalid FALLOW_ACTION_ARTIFACTS_MANIFEST."
  exit 2
fi
# This value also comes from $GITHUB_ENV and goes to $GITHUB_OUTPUT. A line
# break in it would add a step output.
case "${FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE:-}" in
  ""|true|false) ;;
  *)
    echo "::error::Invalid FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE."
    exit 2
    ;;
esac
prepare_artifacts "$ARTIFACTS_DIR" \
  fallow-results.json fallow-results-scoped.json fallow-results.sarif \
  fallow-stderr.log fallow-changed-files.json fallow-pr.diff || exit 2

RESULTS_FILE=$(artifact_path fallow-results.json)
SCOPED_RESULTS_FILE=$(artifact_path fallow-results-scoped.json)
SARIF_FILE=$(artifact_path fallow-results.sarif)
STDERR_FILE=$(artifact_path fallow-stderr.log)
CHANGED_FILES_FILE=$(artifact_path fallow-changed-files.json)
PR_DIFF_ARTIFACT=$(artifact_path fallow-pr.diff)

rm -f "$CHANGED_FILES_FILE" "$PR_DIFF_ARTIFACT"

# `fallow audit` counts an untracked file in the checkout as a changed file. So
# the output of this job stays in a staging directory outside the checkout
# while fallow runs. The exit trap publishes it also when the step fails.
STAGING_DIR=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-output.XXXXXX") || exit 2
publish_staged_output() {
  local file dest failed=0
  [ -n "$STAGING_DIR" ] || return 0
  for file in "$STAGING_DIR"/*; do
    [ -f "$file" ] || continue
    dest=$(artifact_path "${file##*/}")
    if mv -f -- "$file" "$dest"; then
      record_action_artifact "$dest"
    else
      failed=1
    fi
  done
  rm -rf -- "$STAGING_DIR"
  STAGING_DIR=""
  return "$failed"
}
trap 'publish_staged_output || true' EXIT
if [ -n "$INPUT_CHANGED_SINCE" ] && [ -n "${FALLOW_CHANGED_FILES_FILE:-}" ] && \
   [ -s "$FALLOW_CHANGED_FILES_FILE" ]; then
  cp "$FALLOW_CHANGED_FILES_FILE" "$STAGING_DIR/fallow-changed-files.json"
fi
if [ "${FALLOW_DIFF_FILE:-}" = "$SCOPE_DIFF_FILE" ]; then
  cp "$SCOPE_DIFF_FILE" "$STAGING_DIR/fallow-pr.diff"
fi
# The mutation step set this variable after it wrote its files for this job.
if [ -n "${FALLOW_MUTATION_STATUS_FILE:-}" ]; then
  for name in "${FALLOW_MUTATION_ARTIFACTS[@]}"; do
    file=$(artifact_path "$name")
    [ ! -f "$file" ] || mv -- "$file" "$STAGING_DIR/$name"
  done
fi

if [ -n "${GITHUB_ENV:-}" ]; then
  printf '%s\n' \
    "FALLOW_RESULTS_FILE=${RESULTS_FILE}" \
    "FALLOW_SCOPED_RESULTS_FILE=${SCOPED_RESULTS_FILE}" \
    "FALLOW_CHANGED_FILES_FILE=${CHANGED_FILES_FILE}" \
    "FALLOW_SARIF_FILE=${SARIF_FILE}" >> "$GITHUB_ENV"
fi
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  printf '%s\n' \
    "changed_files_unavailable=${FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE:-false}" \
    "changed_since=${INPUT_CHANGED_SINCE}" >> "$GITHUB_OUTPUT"
fi
refuse_fix_apply() {
  echo "::error::The Action only previews fixes. Use dry-run: true. Review the JSON preview, then run fallow fix --plan <FILE> separately."
  exit 2
}
if [ "${INPUT_COMMAND:-}" = fix ] && [ "${INPUT_DRY_RUN:-true}" != true ]; then
  refuse_fix_apply
fi

ARGS=()
[ -n "$INPUT_COMMAND" ] && ARGS+=("$INPUT_COMMAND")
ARGS+=(--root "$INPUT_ROOT" --quiet --format json)
[ -n "${INPUT_CONFIG:-}" ] && ARGS+=(--config "$INPUT_CONFIG")
[ "${INPUT_PRODUCTION:-}" = true ] && ARGS+=(--production)
[ -n "${INPUT_CHANGED_SINCE:-}" ] && ARGS+=(--changed-since "$INPUT_CHANGED_SINCE")
[ -n "${INPUT_WORKSPACE:-}" ] && ARGS+=(--workspace "$INPUT_WORKSPACE")
[ -n "${INPUT_CHANGED_WORKSPACES:-}" ] && ARGS+=(--changed-workspaces "$INPUT_CHANGED_WORKSPACES")
[ "${INPUT_NO_CACHE:-}" = true ] && ARGS+=(--no-cache)
[ -n "${INPUT_THREADS:-}" ] && ARGS+=(--threads "$INPUT_THREADS")
case "$INPUT_COMMAND" in
  security|duplication) ;;
  *)
    case "${INPUT_TYPE_AWARE:-}" in
      true) ARGS+=(--type-aware) ;;
      false) ARGS+=(--no-type-aware) ;;
    esac
    ;;
esac
if [ "$INPUT_COMMAND" != fix ] && [ "${INPUT_REPORT_ONLY:-false}" = true ]; then
  ARGS+=(--report-only)
fi
if [ "$INPUT_COMMAND" != fix ] && [ "${INPUT_FAIL_ON_FINDINGS:-false}" = true ]; then
  ARGS+=(--fail-on-findings)
fi
[ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = true ] && ARGS+=(--fail-on-stale-baseline)
[ -n "${INPUT_SAVE_BASELINE:-}" ] && ARGS+=(--save-baseline "$INPUT_SAVE_BASELINE")
if [ -z "$INPUT_COMMAND" ] || [ "$INPUT_COMMAND" = audit ]; then
  [ -n "${INPUT_ONLY_ANALYSES:-}" ] && ARGS+=(--only-analyses "$INPUT_ONLY_ANALYSES")
  [ -n "${INPUT_SKIP_ANALYSES:-}" ] && ARGS+=(--skip-analyses "$INPUT_SKIP_ANALYSES")
fi

CI_BASELINE=""
if [ -z "$INPUT_COMMAND" ] || [ "$INPUT_COMMAND" = audit ]; then
  CI_BASELINE="${INPUT_BASELINE:-}"
elif [ -n "${INPUT_BASELINE:-}" ]; then
  ARGS+=(--baseline "$INPUT_BASELINE")
fi
[ -n "${INPUT_ONLY_RULES:-}" ] && ARGS+=("--only-rules=$INPUT_ONLY_RULES")
[ -n "${INPUT_SKIP_RULES:-}" ] && ARGS+=("--skip-rules=$INPUT_SKIP_RULES")
case "$INPUT_COMMAND" in
  audit)
    [ -n "${INPUT_GATE:-}" ] && ARGS+=(--gate "$INPUT_GATE")
    [ -n "${INPUT_WORSENED:-}" ] && ARGS+=(--worsened "$INPUT_WORSENED")
    APPROVALS_FILE="${STAGING_DIR}/fallow-approvals.json"
    if ! bash "$(dirname -- "${BASH_SOURCE[0]}")/resolve-approvals.sh" "$APPROVALS_FILE"; then
      exit 2
    fi
    if [ -s "$APPROVALS_FILE" ]; then
      ARGS+=(--approve-config-change-file "$APPROVALS_FILE")
    fi
    ;;
  security)
    [ -n "${INPUT_SECURITY_GATE:-}" ] && ARGS+=(--gate "$INPUT_SECURITY_GATE")
    ;;
  health)
    [ -n "${INPUT_MIN_SCORE:-}" ] && ARGS+=(--min-score "$INPUT_MIN_SCORE")
    [ -n "${INPUT_MIN_SEVERITY:-}" ] && ARGS+=(--min-severity "$INPUT_MIN_SEVERITY")
    [ "${INPUT_SCORE:-}" = true ] && ARGS+=(--score)
    [ "${INPUT_TREND:-}" = true ] && ARGS+=(--trend)
    case "${INPUT_SAVE_SNAPSHOT:-}" in
      "") ;;
      true) ARGS+=(--save-snapshot) ;;
      *) ARGS+=(--save-snapshot "$INPUT_SAVE_SNAPSHOT") ;;
    esac
    ;;
  fix)
    ARGS+=(--dry-run)
    ;;
esac
case "$INPUT_COMMAND" in
  ""|dead-code|architecture)
    [ "${INPUT_FAIL_ON_REGRESSION:-}" = true ] && ARGS+=(--fail-on-regression)
    [ "${INPUT_TOLERANCE:-0}" != 0 ] && ARGS+=(--tolerance "$INPUT_TOLERANCE")
    [ -n "${INPUT_REGRESSION_BASELINE:-}" ] && ARGS+=(--regression-baseline "$INPUT_REGRESSION_BASELINE")
    [ -n "${INPUT_SAVE_REGRESSION_BASELINE:-}" ] && ARGS+=(--save-regression-baseline "$INPUT_SAVE_REGRESSION_BASELINE")
    ;;
esac
case "$INPUT_COMMAND" in
  health|audit)
    [ -n "${INPUT_COVERAGE:-}" ] && ARGS+=(--coverage "$INPUT_COVERAGE")
    [ -n "${INPUT_COVERAGE_ROOT:-}" ] && ARGS+=(--coverage-root "$INPUT_COVERAGE_ROOT")
    ;;
  "")
    # The run without a command has no coverage flags. The CLI reads these
    # variables instead.
    if [ -n "${INPUT_COVERAGE:-}" ]; then export FALLOW_COVERAGE="$INPUT_COVERAGE"; fi
    if [ -n "${INPUT_COVERAGE_ROOT:-}" ]; then export FALLOW_COVERAGE_ROOT="$INPUT_COVERAGE_ROOT"; fi
    ;;
esac
case "$INPUT_COMMAND" in
  health|audit|security)
    [ -n "${INPUT_RUNTIME_COVERAGE:-}" ] && ARGS+=(--runtime-coverage "$INPUT_RUNTIME_COVERAGE")
    ;;
esac

EXTRA_ARGS=()
if [ -n "${INPUT_ARGS:-}" ]; then
  read -ra EXTRA_ARGS <<< "${INPUT_ARGS//[$'\r\n']/ }"
fi
# Events outside the trusted allowlist (for example pull_request_target,
# issue_comment, or workflow_run) run with base-repository secrets and can
# check out fork code. Force code config execution off on those events.
UNTRUSTED_CODE_CONFIG_EVENT=false
case "${EVENT_NAME:-}" in
  ""|pull_request|push|schedule|workflow_dispatch|merge_group) ;;
  *) UNTRUSTED_CODE_CONFIG_EVENT=true ;;
esac
FALLOW_RENDER_PATH_PREFIX_SET=0
FALLOW_RENDER_PATH_PREFIX=""
FILTERED_EXTRA_ARGS=()
for ((i = 0; i < ${#EXTRA_ARGS[@]}; i++)); do
  arg="${EXTRA_ARGS[$i]}"
  case "$arg" in
    --plan|--plan=*|--yes|--force|--dry-run=false)
      if [ -z "$INPUT_COMMAND" ] || [ "$INPUT_COMMAND" = fix ]; then refuse_fix_apply; fi
      FILTERED_EXTRA_ARGS+=("$arg")
      ;;
    --code-config)
      if [ $((i + 1)) -ge "${#EXTRA_ARGS[@]}" ]; then
        echo "::error::--code-config requires a value (allow or deny)"
        exit 2
      fi
      next_val="${EXTRA_ARGS[$((i + 1))]}"
      if [ "$UNTRUSTED_CODE_CONFIG_EVENT" = true ] && [ "$next_val" != "deny" ]; then
        echo "::error::Code config execution is not allowed on $(escape_command_data "$EVENT_NAME") events."
        exit 2
      fi
      FILTERED_EXTRA_ARGS+=("$arg" "$next_val")
      i=$((i + 1))
      ;;
    --code-config=*)
      val="${arg#*=}"
      if [ "$UNTRUSTED_CODE_CONFIG_EVENT" = true ] && [ "$val" != "deny" ]; then
        echo "::error::Code config execution is not allowed on $(escape_command_data "$EVENT_NAME") events."
        exit 2
      fi
      FILTERED_EXTRA_ARGS+=("$arg")
      ;;
    --report-path-prefix|--annotations-path-prefix)
      if [ $((i + 1)) -ge "${#EXTRA_ARGS[@]}" ]; then
        echo "::error::${arg} requires a prefix value"
        exit 2
      fi
      i=$((i + 1))
      FALLOW_RENDER_PATH_PREFIX="${EXTRA_ARGS[$i]}"
      FALLOW_RENDER_PATH_PREFIX_SET=1
      ;;
    --report-path-prefix=*|--annotations-path-prefix=*)
      FALLOW_RENDER_PATH_PREFIX="${arg#*=}"
      FALLOW_RENDER_PATH_PREFIX_SET=1
      ;;
    *) FILTERED_EXTRA_ARGS+=("$arg") ;;
  esac
done
EXTRA_ARGS=()
if [ "${#FILTERED_EXTRA_ARGS[@]}" -gt 0 ]; then
  EXTRA_ARGS=("${FILTERED_EXTRA_ARGS[@]}")
fi
if [ "$UNTRUSTED_CODE_CONFIG_EVENT" = true ]; then
  export FALLOW_CODE_CONFIG=deny
fi
# Either the score or the severity gate can fail. A section selector
# hides complexity findings. Keep all default sections when none is set.
if [ "$INPUT_COMMAND" = health ]; then
  health_gate=false
  section_selected=false
  for arg in "${ARGS[@]}" "${EXTRA_ARGS[@]}"; do
    case "$arg" in
      --complexity) section_selected=false; break ;;
      --min-severity|--min-severity=*) health_gate=true ;;
      --min-score|--min-score=*) health_gate=true; section_selected=true ;;
      --score|--trend|--trend-from|--trend-from=*|--file-scores|--hotspots|\
      --ownership|--ownership-emails|--ownership-emails=*|--targets|--effort|--effort=*|\
      --coverage-gaps|--shallow-directories|--type-coupling)
        section_selected=true ;;
    esac
  done
  if [ "$health_gate" = true ] && [ "$section_selected" = true ]; then
    ARGS+=(--complexity)
  fi
fi
if [ -n "${GITHUB_ENV:-}" ]; then
  if contains_ascii_control "$FALLOW_RENDER_PATH_PREFIX"; then
    echo "::error::Invalid report path prefix."
    exit 2
  fi
  printf '%s\n' \
    "FALLOW_RENDER_PATH_PREFIX_SET=$FALLOW_RENDER_PATH_PREFIX_SET" \
    "FALLOW_RENDER_PATH_PREFIX=$FALLOW_RENDER_PATH_PREFIX" >> "$GITHUB_ENV"
fi
ANALYSIS_STATUS=0
FALLOW_CI_FINDINGS="${INPUT_FINDINGS_GATE:-true}" \
  FALLOW_CI_BASELINE="$CI_BASELINE" \
  FALLOW_CI_EMPTY_ANALYSIS="${INPUT_FAIL_ON_EMPTY_ANALYSIS:-false}" \
  FALLOW_CI_EXCLUDE_UNTRACKED_PATHS_FILE="${FALLOW_ACTION_ARTIFACTS_MANIFEST:-}" \
  fallow "${ARGS[@]}" "${EXTRA_ARGS[@]}" \
  > "$STAGING_DIR/fallow-results.json" 2> "$STAGING_DIR/fallow-stderr.log" || ANALYSIS_STATUS=$?
if [ -n "${APPROVALS_FILE:-}" ]; then
  rm -f -- "$APPROVALS_FILE"
fi
if ! publish_staged_output; then
  echo "::error::Fallow could not write its output files to the artifacts directory."
  exit 2
fi
if [ "$ANALYSIS_STATUS" != 0 ] && [ ! -s "$RESULTS_FILE" ]; then
  replay_without_commands "$STDERR_FILE"
  exit 2
fi
if ! jq -se 'length == 1 and (.[0] | .protocol_version == 1
    and (.exit_code | type == "number" and floor == . and . >= 0 and . <= 255)
    and (.error == true or (.summary.total_findings | type == "number" and floor == . and . >= 0)))' "$RESULTS_FILE" >/dev/null; then
  echo "::error::Fallow failed to run"
  replay_without_commands "$STDERR_FILE"
  replay_without_commands "$RESULTS_FILE"
  echo "Expected one Fallow v4 report with protocol_version 1, exit_code and summary.total_findings."
  exit 2
fi
REPORT_EXIT=$(jq -r '.exit_code' "$RESULTS_FILE")
# The CLI starts a line with "Error: " when it could not write a requested file.
RUN_ERROR=false
if grep -q '^Error: ' "$STDERR_FILE"; then RUN_ERROR=true; fi
if jq -e '.error == true' "$RESULTS_FILE" >/dev/null; then
  MESSAGE=$(jq -r '.message // "Fallow failed"' "$RESULTS_FILE")
  echo "::error::$(escape_command_data "$MESSAGE")"
  exit "$REPORT_EXIT"
fi
FINDINGS=$(jq -r '.summary.total_findings' "$RESULTS_FILE")
echo "Fallow reported $FINDINGS finding(s)."

# Gate names reach the runner output file. Accept only identifiers.
gate_names() {
  jq -sr --arg status "$1" '
    [ .[] | (.gate_outcomes // {}) | to_entries[]
      | select(.key | test("^[a-z][a-z0-9-]*\\z"))
      | select(.value.status == $status) | .key ] | unique | join(",")
  ' "${GATE_REPORTS[@]}"
}
GATE_REPORTS=("$RESULTS_FILE")
if [ -s "${FALLOW_MUTATION_RESULTS_FILE:-}" ] && jq -e 'type == "object"' "$FALLOW_MUTATION_RESULTS_FILE" >/dev/null 2>&1; then
  GATE_REPORTS+=("$FALLOW_MUTATION_RESULTS_FILE")
fi
GATE_FAILED_NAMES=$(gate_names fail)
GATE_WARNED_NAMES=$(gate_names warn)
GATE_SKIPPED_NAMES=$(gate_names skipped)
GATE_PASSED_NAMES=$(gate_names pass)
if [ -n "$GATE_FAILED_NAMES" ]; then
  echo "Fallow gates with status fail: $GATE_FAILED_NAMES"
  if jq -e '.gate_outcomes["health-coverage-gaps"] | .status == "fail" and .enforced == true' "$RESULTS_FILE" >/dev/null; then
    echo "Some files or exports have no test coverage. Run fallow health --coverage-gaps from the same project root. Add tests that use them."
  fi
fi
if [ -n "$GATE_SKIPPED_NAMES" ]; then
  echo "::warning::Fallow skipped these gates: $(escape_command_data "$GATE_SKIPPED_NAMES")."
fi
ANALYSIS_DEGRADED=false
DEGRADED_SUMMARY=$(jq -r '
  [ (.workspace_diagnostics // [])[] | select(.degrades_analysis == true) | .kind ] | unique
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$DEGRADED_SUMMARY" ]; then
  ANALYSIS_DEGRADED=true
  echo "::warning::Fallow ran with degraded inputs: $(escape_command_data "$DEGRADED_SUMMARY"). Some findings or scores were computed over less than the whole project, or from an input that did not load."
fi
# The CLI migration note goes to the debug log. Show it in the job log too.
HIDDEN_MISPLACED=$(jq -r '.misplaced_dependencies_hidden | numbers | select(. > 0)' "$RESULTS_FILE" || true)
if [ -n "$HIDDEN_MISPLACED" ]; then
  echo "::warning::Fallow excluded ${HIDDEN_MISPLACED} misplaced dependency findings before baselines. Set only-rules to unused-deps,misplaced-deps to keep the v3 selection."
fi
REQUESTED_RULES_OFF=$(jq -r '
  [ (.workspace_diagnostics // [])[] | select(.kind == "requested-rule-off") | "\(.rule) (\(.flag))" ]
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$REQUESTED_RULES_OFF" ]; then
  echo "::warning::Fallow did not run these requested checks because their rules are off in config: $(escape_command_data "$REQUESTED_RULES_OFF"). Set each rule to error or warn to run the check."
fi
REQUESTS_UNAPPLIED=$(jq -r '
  [ (.request_outcomes // {}) | to_entries[]
    | select(.value.status != "applied" and .value.affects == "scope")
    | if .value.reason then "\(.key) (\(.value.reason))" else .key end ]
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$REQUESTS_UNAPPLIED" ]; then
  echo "::warning::Fallow could not apply: $(escape_command_data "$REQUESTS_UNAPPLIED"). The findings below cover more of the project than was requested, so do not read this run as scoped to the change."
fi
REQUESTS_EMPTY_SCOPE=$(jq -r '
  [ (.request_outcomes // {}) | to_entries[]
    | select(.value.status == "applied" and .value.affects == "scope" and .value.scope_size == 0)
    | .key ]
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$REQUESTS_EMPTY_SCOPE" ]; then
  echo "::warning::Fallow applied $(escape_command_data "$REQUESTS_EMPTY_SCOPE") over an empty scope, so no finding could survive it and the report below is clean because nothing was analyzable. Check the diff or ref this run was given before reading it as a clean result."
fi

UNMATCHED_CONFIG_PATTERNS=$(jq -r '
  [ (.workspace_diagnostics // [])[]
    | select(.kind == "ignore-findings-pattern-unmatched" or .kind == "ignore-dependencies-glob-unmatched")
    | "\(if .kind == "ignore-findings-pattern-unmatched" then "ignoreFindings" else "ignoreDependencies" end) \(.pattern // "" | gsub("%"; "%25") | gsub("\r"; "%0D") | gsub("\n"; "%0A"))" ]
  | unique
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$UNMATCHED_CONFIG_PATTERNS" ]; then
  echo "::warning::Fallow config entries matched nothing in this run, so they have no effect: ${UNMATCHED_CONFIG_PATTERNS}. Fix a typo, or remove the entry from the config."
fi
if jq -e 'any(.workspace_diagnostics[]?; .kind == "no-source-files-analyzed")' "$RESULTS_FILE" >/dev/null; then
  echo "::warning::Fallow analyzed no source files. Check the root and file filters."
fi
valid_sarif() {
  [ -s "$1" ] && jq -e '
    .version == "2.1.0"
    and (.runs | type == "array" and length > 0)
    and all(.runs[]?; ((.results // []) | type == "array"))
  ' "$1" > /dev/null 2>&1
}

rebase_sarif_file() {
  FALLOW_SARIF_ROOT="${INPUT_ROOT:-.}" \
    FALLOW_SARIF_PREFIX_SET="${FALLOW_RENDER_PATH_PREFIX_SET:-0}" \
    FALLOW_SARIF_PREFIX="${FALLOW_RENDER_PATH_PREFIX:-}" \
    FALLOW_SARIF_RESULTS_FILE="${RESULTS_FILE:-}" \
    node "$(dirname -- "${BASH_SOURCE[0]}")/rebase-sarif.mjs" "$1"
}

SARIF_WRITTEN=false
if { [ "${INPUT_FORMAT:-}" = "sarif" ] || [ "${INPUT_SARIF:-}" = "true" ]; } && \
   [ "$INPUT_COMMAND" != "fix" ]; then
  # Render the saved JSON envelope instead of running semantic analysis again.
  # A valid SARIF run with zero results is required to clear stale alerts.
  rm -f "$SARIF_FILE"
  REPORT_ARGS=(report --from "$RESULTS_FILE" --root "$INPUT_ROOT" --quiet --format sarif)
  [ -n "${INPUT_CONFIG:-}" ] && REPORT_ARGS+=(--config "$INPUT_CONFIG")
  if ! fallow "${REPORT_ARGS[@]}" > "$SARIF_FILE" 2>> "$STDERR_FILE" \
     || ! valid_sarif "$SARIF_FILE" \
     || ! rebase_sarif_file "$SARIF_FILE" 2>> "$STDERR_FILE" \
     || ! valid_sarif "$SARIF_FILE"; then
    echo "::warning::Fallow could not render SARIF."
    rm -f "$SARIF_FILE"
  else
    SARIF_WRITTEN=true
    record_action_artifact "$SARIF_FILE"
  fi
fi
# --- Surface warnings from stderr ---

if [ -s "$STDERR_FILE" ]; then
  while IFS= read -r line; do
    case "$line" in
      "note: config approval "*)
        echo "::warning::$(escape_command_data "$line")"
        ;;
      *)
        echo "::debug::$(escape_command_data "$line")"
        ;;
    esac
  done < "$STDERR_FILE"
fi

VERDICT=$(jq -r '.verdict // ""' "$RESULTS_FILE")
# An event such as push, schedule or workflow_dispatch has no base commit.
# actions/checkout makes the branch track its remote, so the base that the CLI
# detects is HEAD itself, and the audit checks no commit.
event_has_no_base() {
  [ -z "${INPUT_CHANGED_SINCE:-}${FALLOW_AUDIT_BASE:-}${PR_BASE_SHA:-}${MERGE_GROUP_BASE_SHA:-}" ] || return 1
  case "${EVENT_NAME:-}" in
    ""|pull_request*|merge_group) return 1 ;;
  esac
}
if [ "$INPUT_COMMAND" = "audit" ]; then
  AUDIT_CHANGED=$(jq -r '.changed_files_count | numbers' "$RESULTS_FILE")
  # base_description is null when the user selected the base.
  AUDIT_DETECTED_BASE=$(jq -r 'if .base_description then .base_ref else "" end' "$RESULTS_FILE")
  HEAD_SHA=$(git -C "$INPUT_ROOT" rev-parse HEAD 2>/dev/null || true)
  if event_has_no_base && [ -n "$HEAD_SHA" ] && [ "$AUDIT_DETECTED_BASE" = "$HEAD_SHA" ]; then
    AUDIT_CHECKED="checked nothing"
    if [ "${AUDIT_CHANGED:-0}" != 0 ]; then
      AUDIT_CHECKED="checked only ${AUDIT_CHANGED} uncommitted file(s) in the checkout, and no commit"
    fi
    echo "::warning::Fallow audit ${AUDIT_CHECKED}. The $(escape_command_data "$EVENT_NAME") event has no base commit and changed-since is not set, so the audit compared HEAD with itself. Run the audit on pull_request events, or set changed-since. For a push, you can use \${{ github.event.before }}. On the first push of a branch that value is all zeros, and the audit exits with code 2."
    # In a shallow clone, the CLI skips the verdict gate and exits with code 2.
    # This event cannot supply the base that the gate needs, so the skipped
    # gate alone does not fail the step. A second skipped gate does. So does a
    # requested file that the CLI could not write, a process that crashed after
    # it wrote the report, and a shallow tag.
    if [ "$ANALYSIS_STATUS" = 2 ] && [ "$REPORT_EXIT" = 2 ] && [ "${GITHUB_REF_TYPE:-}" != tag ] && \
       [ "$GATE_SKIPPED_NAMES" = audit-verdict ] && [ -z "$GATE_FAILED_NAMES" ] && [ "$RUN_ERROR" = false ]; then
      REPORT_EXIT=0
    fi
  elif [ "$AUDIT_CHANGED" = 0 ]; then
    AUDIT_BASE_REF=$(jq -r '.base_ref // "its base" | tostring' "$RESULTS_FILE")
    echo "::warning::Fallow audit compared no changed files against $(escape_command_data "$AUDIT_BASE_REF"), so its $(escape_command_data "${VERDICT:-pass}") verdict checked nothing. The base and HEAD have no file difference."
  fi
fi

{
  printf '%s\n' \
    "findings=$FINDINGS" "results=$RESULTS_FILE" "command=$INPUT_COMMAND" \
    "gates_failed=$GATE_FAILED_NAMES" "gates_warned=$GATE_WARNED_NAMES" \
    "gates_passed=$GATE_PASSED_NAMES" "gates_skipped=$GATE_SKIPPED_NAMES" \
    "analysis_degraded=$ANALYSIS_DEGRADED"
  write_delimited_output baseline_path "${INPUT_BASELINE:-}"
  write_delimited_output requests_unapplied "$REQUESTS_UNAPPLIED"
  jq -r '
    def field($name; $value): "\($name)=\($value | if . == null then "" else tostring end | gsub("[\\r\\n]"; " "))";
    field("verdict"; .verdict),
    field("gate"; if .kind == "security" then .gate.mode else .attribution.gate end),
    (if .kind == "combined" or .kind == "audit" then (.baseline_staleness | .dead_code // .architecture) else .baseline_staleness end |
      field("baseline_entries"; .baseline_entries),
      field("baseline_matched"; .matched_entries),
      field("baseline_stale_entries"; .stale_entries),
      field("baseline_tightenable_entries"; .tightenable_entries),
      field("baseline_advisory"; .warning),
      field("baseline_change_scoped"; .change_scoped),
      field("baseline_scope_reasons"; ((.scope_reasons // []) | join(", "))),
      field("baseline_gate_trips"; .gate_trips))
  ' "$RESULTS_FILE"
  if [ "$SARIF_WRITTEN" = true ] && [ -f "$SARIF_FILE" ]; then printf 'sarif=%s\n' "$SARIF_FILE"; fi
} >> "$GITHUB_OUTPUT"

# Exit code 2 means that the run did not do all that it was asked. No gate
# states the reason, so show the messages of the CLI.
if [ "$REPORT_EXIT" = 2 ]; then
  replay_without_commands "$STDERR_FILE"
fi
if [ "$REPORT_EXIT" != 0 ]; then
  echo "::error::Fallow exited with code $REPORT_EXIT. Failed gates: ${GATE_FAILED_NAMES:-none}."
fi
exit "$REPORT_EXIT"
