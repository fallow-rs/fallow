#!/usr/bin/env bash
set -euo pipefail

# Post a native GitHub Check Run (`Fallow`) from the typed PR decision sidecar.
# Env contract: see the `Post check run` step env block in action.yml.

# shellcheck source=artifacts.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/artifacts.sh"
# shellcheck source=render-common.sh
. "$(dirname -- "${BASH_SOURCE[0]}")/render-common.sh"

if [ -n "${INPUT_CHECK_RUN+set}" ]; then
  case "$INPUT_CHECK_RUN" in
    auto|true|false) ;;
    *)
      echo "::error::Invalid 'check-run' input. Use 'auto', 'true', or 'false'."
      exit 2
      ;;
  esac
fi

if [ -n "${GITHUB_OUTPUT:-}" ]; then
  echo "decision_file=" >> "$GITHUB_OUTPUT"
fi

# Allowlist commit-bearing events that are safe for check-run publication.
# Check this before artifact preflight so excluded events like
# pull_request_target never touch workspace files or fail on check artifacts.
EVENT="${EVENT_NAME:-}"
case "$EVENT" in
  pull_request)
    CHECK_HEAD_SHA="${PR_HEAD_SHA:-${GITHUB_SHA:-}}"
    ;;
  merge_group)
    CHECK_HEAD_SHA="${MERGE_GROUP_HEAD_SHA:-${GITHUB_SHA:-}}"
    ;;
  push|schedule|workflow_dispatch)
    CHECK_HEAD_SHA="${GITHUB_SHA:-}"
    ;;
  *)
    printf '::warning::Skipped the Fallow check run: event '\''%s'\'' is not eligible for check-run publication\n' \
      "$(escape_command_data "${EVENT:-unknown}")"
    exit 0
    ;;
esac

if [ -z "$CHECK_HEAD_SHA" ]; then
  echo "::warning::Skipped the Fallow check run: no commit SHA is available for event '$(escape_command_data "$EVENT")'"
  exit 0
fi

# Preflight every destination before removing or writing any artifact so
# symlinks, directories, or FIFOs always fail closed with exit 2.
prepare_artifacts "${FALLOW_ARTIFACTS_DIR:-.}" \
  fallow-pr-decision.json fallow-pr-details.json \
  fallow-check-run-render-stderr.log fallow-check-run.json \
  fallow-check-run-stderr.log fallow-check-run-decision.json || exit 2

: "${GH_REPO:?GH_REPO is required}"

_FALLOW_TMPS=()
_FALLOW_RECORDED_ARTIFACTS=()
cleanup_check_run_step() {
  rm -f "${_FALLOW_TMPS[@]:-}"
  if [ "${#_FALLOW_RECORDED_ARTIFACTS[@]}" -gt 0 ]; then
    record_action_artifact "${_FALLOW_RECORDED_ARTIFACTS[@]}"
  fi
}
trap cleanup_check_run_step EXIT

PR_DECISION_FILE=$(artifact_path fallow-pr-decision.json)
PR_DETAILS_FILE=$(artifact_path fallow-pr-details.json)
RENDER_STDERR_FILE=$(artifact_path fallow-check-run-render-stderr.log)
CHECK_RUN_FILE=$(artifact_path fallow-check-run.json)
CHECK_RUN_STDERR_FILE=$(artifact_path fallow-check-run-stderr.log)
CHECK_RUN_DECISION_FILE=$(artifact_path fallow-check-run-decision.json)

rm -f -- "$CHECK_RUN_FILE" "$CHECK_RUN_STDERR_FILE" "$CHECK_RUN_DECISION_FILE" "$RENDER_STDERR_FILE"

# Reuse an existing decision only when the comment step in this action run
# confirmed writing it to the prepared path. Otherwise clear any stale file and
# render fresh so an earlier run or a repo-committed file cannot spoof a check.
if [ -n "${FALLOW_PRE_RENDERED_DECISION:-}" ] \
    && [ "$FALLOW_PRE_RENDERED_DECISION" = "$PR_DECISION_FILE" ] \
    && is_valid_pr_decision "$PR_DECISION_FILE"; then
  :
else
  rm -f -- "$PR_DECISION_FILE" "$PR_DETAILS_FILE"
  case "${FALLOW_SUMMARY_SCOPE:-all}" in
    ""|all|diff)
      export FALLOW_SUMMARY_SCOPE="${FALLOW_SUMMARY_SCOPE:-all}"
      ;;
    *)
      printf '::warning::Unsupported FALLOW_SUMMARY_SCOPE '\''%s'\'', expected '\''all'\'' or '\''diff'\''; using '\''all'\''\n' \
        "$(escape_command_data "${FALLOW_SUMMARY_SCOPE}")"
      export FALLOW_SUMMARY_SCOPE="all"
      ;;
  esac
  [ -n "${FALLOW_COMMENT_ID:-}" ] || unset FALLOW_COMMENT_ID

  RENDER_TMP=$(mktemp)
  _FALLOW_TMPS+=("$RENDER_TMP")
  _FALLOW_RECORDED_ARTIFACTS+=("$PR_DECISION_FILE" "$PR_DETAILS_FILE" "$RENDER_STDERR_FILE")
  if ! FALLOW_PR_DECISION_FILE="$PR_DECISION_FILE" \
       FALLOW_PR_DETAILS_FILE="$PR_DETAILS_FILE" \
       render_with_fallow pr-comment-github "$RENDER_TMP" "$RENDER_STDERR_FILE" "check runs"; then
    echo "::warning::Failed to render Fallow check run decision"
    exit 0
  fi
  if ! is_valid_pr_decision "$PR_DECISION_FILE"; then
    echo "::warning::Skipped the Fallow check run: fallow did not write a valid PR decision surface"
    exit 0
  fi
fi

# Publish the validated fresh decision path before posting so downstream
# annotation rendering can reuse it even if the GitHub Checks API rejects the
# token (for example, read-only GITHUB_TOKEN on a fork PR).
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  echo "decision_file=${PR_DECISION_FILE}" >> "$GITHUB_OUTPUT"
fi

if [ -z "${GH_TOKEN:-}" ]; then
  echo "::warning::Skipped the Fallow check run: no GitHub token is available"
  exit 0
fi

POST_DECISION_FILE="$PR_DECISION_FILE"
# Strip check-run annotations on a copy when workflow annotations already mark
# the diff, when annotations are disabled, or when review comments replace them.
# Keep fallow-pr-decision.json intact for downstream steps and uploaded artifacts.
if [ "${FALLOW_WORKFLOW_ANNOTATIONS:-false}" = "true" ] \
    || [ "${INPUT_ANNOTATIONS:-true}" = "false" ] \
    || [ "${INPUT_REVIEW_COMMENTS:-false}" = "true" ]; then
  if jq '.annotations = []' "$PR_DECISION_FILE" > "$CHECK_RUN_DECISION_FILE"; then
    _FALLOW_RECORDED_ARTIFACTS+=("$CHECK_RUN_DECISION_FILE")
    POST_DECISION_FILE="$CHECK_RUN_DECISION_FILE"
  else
    rm -f -- "$CHECK_RUN_DECISION_FILE"
    echo "::warning::Skipped the Fallow check run: failed to strip annotations from decision file"
    exit 0
  fi
fi

CHECK_RUN_ARGS=(
  ci post-check-run
  --provider github
  --decision "$POST_DECISION_FILE"
  --repo "$GH_REPO"
  --head-sha "$CHECK_HEAD_SHA"
)
[ -n "${GITHUB_API_URL:-}" ] && CHECK_RUN_ARGS+=(--api-url "$GITHUB_API_URL")
CHECK_RUN_ARGS+=(--format json)

_FALLOW_RECORDED_ARTIFACTS+=("$CHECK_RUN_FILE" "$CHECK_RUN_STDERR_FILE")
if ! fallow "${CHECK_RUN_ARGS[@]}" \
    > "$CHECK_RUN_FILE" \
    2> "$CHECK_RUN_STDERR_FILE"; then
  echo "::warning::Failed to post Fallow check run: $(escape_command_data "$(post_error_message "$CHECK_RUN_FILE")")"
  exit 0
fi

echo "Fallow check run posted (${CHECK_HEAD_SHA:0:7})"
