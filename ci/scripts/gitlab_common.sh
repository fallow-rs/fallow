#!/usr/bin/env bash

# Shared helpers for GitLab MR integration scripts.

# Track mktemp files so an EXIT trap cleans them up on signal or early exit.
_FALLOW_TMPS=()
trap 'rm -f "${_FALLOW_TMPS[@]:-}"' EXIT

FALLOW_RENDER_ARGS=()

# shellcheck source=mutation_common.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/mutation_common.sh"

# Appends the mutation arguments of `fallow report` to FALLOW_RENDER_ARGS.
# `report` refuses them with a fix envelope, so a fix job renders without the
# mutation result.
append_mutation_render_args() {
  [ "${FALLOW_COMMAND:-}" != "fix" ] || return 0
  local arg
  while IFS= read -r arg; do
    FALLOW_RENDER_ARGS+=("$arg")
  done < <(fallow_mutation_render_args)
}

prepare_fallow_render_args() {
  local format=$1
  local results_file="${FALLOW_RESULTS_FILE:-fallow-results.json}"
  local root="${FALLOW_ROOT:-${INPUT_ROOT:-.}}"
  [ -s "$results_file" ] || return 1
  FALLOW_RENDER_ARGS=(
    report
    --from "$results_file"
    --root "$root"
    --quiet
    --format "$format"
  )
  [ -n "${FALLOW_CONFIG:-}" ] && FALLOW_RENDER_ARGS+=(--config "$FALLOW_CONFIG")
  [ -n "${FALLOW_WORKSPACE:-}" ] && FALLOW_RENDER_ARGS+=(--workspace "$FALLOW_WORKSPACE")
  [ "${FALLOW_RENDER_PATH_PREFIX_SET:-0}" = "1" ] \
    && FALLOW_RENDER_ARGS+=(--report-path-prefix "${FALLOW_RENDER_PATH_PREFIX:-}")
  append_mutation_render_args
  export FALLOW_DIFF_FILTER="${FALLOW_DIFF_FILTER:-added}"
}

curl_retry() {
  local attempts="${FALLOW_API_RETRIES:-3}"
  local delay="${FALLOW_API_RETRY_DELAY:-2}"
  local attempt=1
  local err out
  err=$(mktemp)
  _FALLOW_TMPS+=("$err")
  out=$(mktemp)
  _FALLOW_TMPS+=("$out")
  while true; do
    if curl -fsS --write-out '%{stderr}\n%{http_code}\n' "$@" >"$out" 2>"$err"; then
      cat "$out"
      rm -f "$err" "$out"
      return 0
    fi
    # curl writes the HTTP status on the last line, after any diagnostic.
    local status
    status=$(tail -n 1 "$err")
    if [ "$attempt" -ge "$attempts" ] || [[ ! "$status" =~ ^(429|502|503|504)$ ]]; then
      cat "$err" >&2
      rm -f "$err" "$out"
      return 1
    fi
    echo "WARNING: GitLab API HTTP $status; retrying (${attempt}/${attempts})" >&2
    sleep "$delay"
    attempt=$((attempt + 1))
  done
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

# Refuses each job file name that is a symlink or not a regular file, so a
# link in the checkout never redirects a write of the job.
gitlab_check_job_files() {
  local name
  for name in "$@"; do
    if [ -L "$name" ] || { [ -e "$name" ] && [ ! -f "$name" ]; }; then
      echo "ERROR: ${name} must be a regular file, not a symlink or another file type" >&2
      return 2
    fi
  done
}
