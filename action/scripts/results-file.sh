#!/usr/bin/env bash
# The summary and annotations must use the same changed files.
source "$(dirname -- "${BASH_SOURCE[0]}")/artifacts.sh"

resolve_results_file() {
  local results_file="${FALLOW_RESULTS_FILE:-fallow-results.json}"
  local scoped_file="${FALLOW_SCOPED_RESULTS_FILE:-fallow-results-scoped.json}"
  local changed_file="${FALLOW_CHANGED_FILES_FILE:-fallow-changed-files.json}"
  if [ -n "${CHANGED_SINCE:-}" ] && [ "${FALLOW_COMMAND:-}" != fix ]; then
    if [ ! -s "$changed_file" ]; then
      echo "::error::Fallow needs the changed file list. Set fetch-depth: 0 in actions/checkout or check access to the pull request files." >&2
      return 2
    fi
    fallow_artifact_check "$scoped_file" || return 2
    if ! "${FALLOW_BIN:-fallow}" report --from "$results_file" --root "${INPUT_ROOT:-.}" \
        --changed-files "$changed_file" --format json --quiet > "$scoped_file"; then
      echo "::error::Fallow could not scope the saved report to the changed files." >&2
      return 2
    fi
    record_action_artifact "$scoped_file"
    results_file="$scoped_file"
  fi
  printf '%s\n' "$results_file"
}
