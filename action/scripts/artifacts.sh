#!/usr/bin/env bash

# shellcheck source=../../ci/scripts/mutation_common.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/../../ci/scripts/mutation_common.sh"

prepare_artifacts() {
  local dir=$1 name
  shift
  fallow_artifact_check "$dir" directory || return 2
  for name in "$@"; do
    fallow_artifact_check "$dir/$name" || return 2
  done
  if ! mkdir -p -- "$dir"; then
    printf '%s\n' '::error::Failed to create the artifact directory.' >&2
    return 2
  fi
}

fallow_artifacts_manifest_dir() {
  printf '%s/fallow-scope\n' "${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
}

valid_action_artifacts_manifest() {
  local manifest=$1
  local LC_ALL=C
  [ -n "$manifest" ] || return 1
  [[ ! "$manifest" =~ [[:cntrl:]] ]] || return 1
  local scope_dir manifest_dir manifest_base phys_scope phys_dir
  scope_dir=$(fallow_artifacts_manifest_dir)
  [ -d "$scope_dir" ] && [ ! -L "$scope_dir" ] || return 1
  manifest_dir=$(dirname -- "$manifest")
  manifest_base=$(basename -- "$manifest")
  [[ "$manifest_base" =~ ^action-artifacts\.[A-Za-z0-9._-]+$ ]] || return 1
  [[ "$manifest_base" != *..* ]] || return 1
  [ -d "$manifest_dir" ] && [ ! -L "$manifest_dir" ] || return 1
  phys_scope=$(cd -- "$scope_dir" 2>/dev/null && pwd -P) || return 1
  phys_dir=$(cd -- "$manifest_dir" 2>/dev/null && pwd -P) || return 1
  [ -n "$phys_scope" ] && [ "$phys_dir" = "$phys_scope" ] || return 1
  [ -f "$manifest" ] && [ ! -L "$manifest" ]
}

ensure_action_artifacts_manifest() {
  local scope_dir=$1
  if [ -n "${FALLOW_ACTION_ARTIFACTS_MANIFEST:-}" ]; then
    if ! valid_action_artifacts_manifest "$FALLOW_ACTION_ARTIFACTS_MANIFEST" \
       || [ ! -w "$FALLOW_ACTION_ARTIFACTS_MANIFEST" ]; then
      printf '%s\n' '::error::Invalid FALLOW_ACTION_ARTIFACTS_MANIFEST.' >&2
      return 2
    fi
    export FALLOW_ACTION_ARTIFACTS_MANIFEST
    return 0
  fi
  [ -n "${GITHUB_ENV:-}" ] || return 0
  if [ -L "$scope_dir" ]; then
    printf '%s\n' '::error::Invalid scope directory for action artifacts manifest.' >&2
    return 2
  fi
  mkdir -p -- "$scope_dir" || return 2
  [ -d "$scope_dir" ] && [ ! -L "$scope_dir" ] || return 2
  FALLOW_ACTION_ARTIFACTS_MANIFEST=$(mktemp "$scope_dir/action-artifacts.XXXXXX") || return 2
  if command -v cygpath >/dev/null 2>&1; then
    FALLOW_ACTION_ARTIFACTS_MANIFEST=$(cygpath -m "$FALLOW_ACTION_ARTIFACTS_MANIFEST")
  fi
  export FALLOW_ACTION_ARTIFACTS_MANIFEST
  printf 'FALLOW_ACTION_ARTIFACTS_MANIFEST=%s\n' "$FALLOW_ACTION_ARTIFACTS_MANIFEST" >> "$GITHUB_ENV"
}

record_action_artifact() {
  local manifest="${FALLOW_ACTION_ARTIFACTS_MANIFEST:-}"
  [ -n "$manifest" ] || return 0
  valid_action_artifacts_manifest "$manifest" && [ -w "$manifest" ] || return 0
  local file dir dir_w abs
  for file in "$@"; do
    [ -n "$file" ] && [ -f "$file" ] && [ ! -L "$file" ] || continue
    dir=$(cd -- "$(dirname -- "$file")" 2>/dev/null && pwd -P) || continue
    if command -v cygpath >/dev/null 2>&1; then
      dir=$(cygpath -m "$dir")
    elif dir_w=$(cd -- "$dir" 2>/dev/null && pwd -W 2>/dev/null); then
      dir=$dir_w
    fi
    abs="$dir/$(basename -- "$file")"
    grep -Fqx -- "$abs" "$manifest" 2>/dev/null || printf '%s\n' "$abs" >> "$manifest"
  done
}
