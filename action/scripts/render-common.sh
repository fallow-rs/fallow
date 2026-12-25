#!/usr/bin/env bash
# Shared render helpers for the Action steps that call `fallow report`:
# comment.sh, review.sh, summary.sh and annotate.sh source this file. It
# defines functions and variables only. The caller owns the EXIT handler.
#
# Optional env: FALLOW_ARTIFACTS_DIR, FALLOW_RESULTS_FILE, FALLOW_ROOT,
#   INPUT_ROOT, INPUT_CONFIG, INPUT_WORKSPACE,
#   FALLOW_RENDER_PATH_PREFIX_SET,
#   FALLOW_RENDER_PATH_PREFIX, FALLOW_DIFF_FILTER, FALLOW_DIFF_FILE,
#   FALLOW_SCOPE_WHOLE_PROJECT, and the mutation variables
#   of fallow_mutation_render_args (
#   FALLOW_MUTATION_NOT_RUN, FALLOW_MUTATION_STATUS_FILE,
#   FALLOW_MUTATION_RESULTS_FILE).

# shellcheck source=../../ci/scripts/mutation_common.sh
. "$(dirname -- "${BASH_SOURCE[0]}")/../../ci/scripts/mutation_common.sh"
# shellcheck source=workflow-command.sh
. "$(dirname -- "${BASH_SOURCE[0]}")/workflow-command.sh"

artifact_path() {
  local filename=$1
  local dir="${FALLOW_ARTIFACTS_DIR:-.}"
  if [ "$dir" = "." ]; then
    printf '%s\n' "$filename"
  else
    mkdir -p "$dir"
    printf '%s/%s\n' "$dir" "$filename"
  fi
}

# True when the JSON error document in the file says that fallow could not
# read the existing comments, so a post could duplicate them. A post command
# with `--format json` writes that document to stdout when it fails.
is_dedup_lookup_failure() {
  jq -e '.error == true and .code == "FALLOW_CI_DEDUP_LOOKUP_FAILED"' "$1" > /dev/null 2>&1
}

# The message of the JSON error document in the file, or a generic reason
# when the file holds none.
post_error_message() {
  jq -r '.message // empty' "$1" 2> /dev/null | head -n 1 | grep . || printf 'see the job log\n'
}

# True when the file holds exactly one JSON object matching the required
# fallow-pr-decision/v1 fields consumed by post-check-run and annotate.sh.
is_valid_pr_decision() {
  [ -s "$1" ] && jq -es '
    length == 1
    and (.[0] | type == "object"
      and .schema == "fallow-pr-decision/v1"
      and (.title | type == "string")
      and (.conclusion | type == "string")
      and (.gates | type == "array")
      and (.annotations | type == "array")
      and (.details | type == "object")
      and (.details.summary_markdown | type == "string"))
  ' "$1" > /dev/null 2>&1
}

MUTATION_RENDER_ARGS=()

# Sets MUTATION_RENDER_ARGS to the mutation arguments of `fallow report`. The
# array is empty when the job ran no mutation step. Append it with
# ${MUTATION_RENDER_ARGS[@]+"${MUTATION_RENDER_ARGS[@]}"}, because bash before
# 4.4 treats an empty array as unset under `set -u`.
load_mutation_render_args() {
  MUTATION_RENDER_ARGS=()
  [ "${FALLOW_COMMAND:-}" != fix ] || return 0
  local arg
  while IFS= read -r arg; do
    MUTATION_RENDER_ARGS+=("$arg")
  done < <(fallow_mutation_render_args)
}

render_with_fallow() {
  local format=$1
  local output=$2
  local render_stderr=$3
  local results_file="${FALLOW_RESULTS_FILE:-fallow-results.json}"
  local root="${FALLOW_ROOT:-${INPUT_ROOT:-.}}"
  [ -s "$results_file" ] || return 1
  args=(report --from "$results_file" --root "$root" --quiet --format "$format")
  [ -n "${INPUT_CONFIG:-}" ] && args+=(--config "$INPUT_CONFIG")
  [ -n "${INPUT_WORKSPACE:-}" ] && args+=(--workspace "$INPUT_WORKSPACE")
  [ "${FALLOW_RENDER_PATH_PREFIX_SET:-0}" = "1" ] \
    && args+=(--report-path-prefix "${FALLOW_RENDER_PATH_PREFIX:-}")
  load_mutation_render_args
  args+=(${MUTATION_RENDER_ARGS[@]+"${MUTATION_RENDER_ARGS[@]}"})
  export FALLOW_DIFF_FILTER="${FALLOW_DIFF_FILTER:-added}"
  local render_status=0
  local diff_file="${FALLOW_DIFF_FILE:-}"
  # The job can fail for a finding outside the diff when the analysis covers the
  # whole project, so the comment lists all findings. A review comment needs a
  # line of the diff.
  if [ "$format" = pr-comment-github ] && [ "${FALLOW_SCOPE_WHOLE_PROJECT:-}" = true ]; then
    diff_file=""
  fi
  FALLOW_DIFF_FILE="$diff_file" fallow "${args[@]}" > "$output" 2> "$render_stderr" || render_status=$?
  # Surface fallow's structured-error envelope before the shape check, so the
  # actual CLI message lands in the workflow log instead of a generic warning.
  if jq -e '.error == true' "$output" > /dev/null 2>&1; then
    echo "::warning::fallow render failed: $(escape_command_data "$(jq -r '.message // "unknown error"' "$output")")"
    return 1
  fi
  if [ "$render_status" -ne 0 ]; then
    echo "::warning::fallow render failed (exit ${render_status})"
    replay_without_commands "$render_stderr"
    return 1
  fi
  return 0
}
