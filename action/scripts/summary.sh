#!/usr/bin/env bash
set -euo pipefail

. "$(dirname "${BASH_SOURCE[0]}")/results-file.sh"
. "$(dirname "${BASH_SOURCE[0]}")/render-common.sh"

# The changed-files disclaimer appended when results were scoped to a diff.
scoping_footnote() {
  local commit_url="${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-}/commit/${CHANGED_SINCE}"
  local health=""
  # Only a run with health metrics has a whole-project part to name.
  case "${FALLOW_COMMAND:-}" in
    ""|health) health=" Health metrics cover the whole project." ;;
  esac
  printf '%s' "*Issue counts cover the files changed since [\`${CHANGED_SINCE:0:7}\`](${commit_url}).${health}*"
}

emit_summary() {
  local input_file
  input_file=$(resolve_results_file) || exit 2

  local args=(report --from "$input_file" --root "${INPUT_ROOT:-.}" --format github-summary)
  [ "${FALLOW_RENDER_PATH_PREFIX_SET:-0}" = "1" ] \
    && args+=(--report-path-prefix "${FALLOW_RENDER_PATH_PREFIX:-}")
  load_mutation_render_args
  args+=(${MUTATION_RENDER_ARGS[@]+"${MUTATION_RENDER_ARGS[@]}"})
  local rendered err_file
  err_file=$(mktemp)
  if ! rendered=$("${FALLOW_BIN:-fallow}" "${args[@]}" 2>"$err_file"); then
    cat "$err_file" >&2
    rm -f "$err_file"
    echo "::warning::fallow native summary render failed (fallow report --format github-summary)"
    return 1
  fi
  rm -f "$err_file"
  # Empty render: the binary succeeded but had nothing to say. Do not write a
  # blank section.
  [ -n "$rendered" ] || return 1

  local scoped_file="${FALLOW_SCOPED_RESULTS_FILE:-fallow-results-scoped.json}"
  if [ "$input_file" = "$scoped_file" ]; then
    rendered="${rendered}"$'\n\n'"$(scoping_footnote)"
  fi

  echo "$rendered" >> "$GITHUB_STEP_SUMMARY"
  echo "fallow: summary rendered via native github-summary" >&2
  return 0
}
append_degraded_note() {
  [ -n "${GITHUB_STEP_SUMMARY:-}" ] || return 0
  # The degrading kinds are not all about files: a plugin config a reader could
  # not read, a health input that did not load, and a coverage snapshot the run
  # could not use all set this flag. The sentence therefore states what every
  # degrading kind has in common, wording it the way the analyze step already
  # words its own warning, instead of claiming files were skipped.
  if [ "${FALLOW_ANALYSIS_DEGRADED:-}" = "true" ]; then
    printf '%s\n\n' "> **Analysis was degraded.** Some findings or scores were computed over less than the whole project, or from an input that did not load." >> "$GITHUB_STEP_SUMMARY"
  fi
}


append_degraded_note
if ! emit_summary; then
  echo "::warning::Fallow could not render the job summary."
fi
