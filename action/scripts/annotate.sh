#!/usr/bin/env bash
set -euo pipefail
# shellcheck source=action/scripts/results-file.sh
. "$(dirname "${BASH_SOURCE[0]}")/results-file.sh"
# shellcheck source=action/scripts/render-common.sh
. "$(dirname "${BASH_SOURCE[0]}")/render-common.sh"

MAX="${MAX_ANNOTATIONS:-50}"
if ! [[ "$MAX" =~ ^[1-9][0-9]*$ ]]; then
  echo "::warning::max-annotations must be a positive integer, got: $(escape_command_data "$MAX_ANNOTATIONS"). Using default: 50"
  MAX=50
fi

_FALLOW_TMPS=()
trap 'rm -f "${_FALLOW_TMPS[@]:-}"' EXIT
emit_annotations() {
  local input_file
  input_file=$(resolve_results_file) || exit 2

  local native_file
  native_file=$(mktemp)
  _FALLOW_TMPS+=("$native_file")

  local args=(report --from "$input_file" --root "${INPUT_ROOT:-.}" --format github-annotations)
  [ "${FALLOW_RENDER_PATH_PREFIX_SET:-0}" = "1" ] \
    && args+=(--report-path-prefix "${FALLOW_RENDER_PATH_PREFIX:-}")
  load_mutation_render_args
  args+=(${MUTATION_RENDER_ARGS[@]+"${MUTATION_RENDER_ARGS[@]}"})
  local err_file
  err_file=$(mktemp)
  _FALLOW_TMPS+=("$err_file")
  if ! "${FALLOW_BIN:-fallow}" "${args[@]}" > "$native_file" 2>"$err_file"; then
    replay_without_commands "$err_file"
    echo "::warning::fallow native annotation render failed (fallow report --format github-annotations)"
    return 1
  fi

  local total
  total=$(wc -l < "$native_file" | tr -d ' ')
  if [ "$total" -gt 0 ]; then
    head -n "$MAX" "$native_file"
    if [ "$total" -gt "$MAX" ]; then
      echo "::notice::Showing ${MAX} of ${total} annotations. Increase max-annotations to see more."
    fi
  fi
  echo "fallow: annotations rendered via native github-annotations" >&2
  return 0
}

if ! emit_annotations; then
  echo "::warning::Fallow could not render annotations."
fi
