#!/usr/bin/env bash
set -eo pipefail

# Compute Fallow analysis cache keys, deduplicate restores per root within one
# job, and warn when artifacts-dir lies inside <root>/.fallow.

# shellcheck source=workflow-command.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/workflow-command.sh"

sha256_hex() {
  local digest
  if command -v sha256sum > /dev/null 2>&1; then
    digest=$(printf '%s' "$1" | sha256sum)
  else
    digest=$(printf '%s' "$1" | shasum -a 256)
  fi
  printf '%s\n' "${digest%% *}"
}

contains_ascii_control() {
  local LC_ALL=C
  [[ "$1" =~ [[:cntrl:]] ]]
}

normalize_rel_path() {
  local p="$1"
  local slash="/"
  p="${p//\\/$slash}"
  while [[ "$p" == *//* ]]; do
    p="${p//\/\//$slash}"
  done
  while [[ "$p" == ./* ]]; do
    p="${p#./}"
  done
  while [[ "$p" == */./* ]]; do
    p="${p//\/.\//$slash}"
  done
  while [[ "$p" == */. ]]; do
    p="${p%/.}"
  done
  while [[ "$p" == */ && "$p" != "/" ]]; do
    p="${p%/}"
  done
  if [ -z "$p" ]; then
    p="."
  fi
  printf '%s\n' "$p"
}

is_safe_rel_path() {
  local p="$1"
  [ -n "$p" ] || return 1
  contains_ascii_control "$p" && return 1
  [[ "$p" != /* ]] || return 1
  [[ "$p" != -* ]] || return 1
  [[ ! "$p" =~ (^|/)\.\.(/|$) ]] || return 1
  return 0
}

canonical_root_id() {
  local root_raw="$1"
  local phys=""
  if [ -d "$root_raw" ]; then
    phys=$(cd -- "$root_raw" 2>/dev/null && pwd -P) || phys=""
  fi
  if [ -z "$phys" ]; then
    phys=$(normalize_rel_path "$root_raw")
  fi
  local digest
  digest=$(sha256_hex "$phys")
  printf '%s\n' "${digest:0:16}"
}

prepare_cache_key() {
  local root_raw="${INPUT_ROOT:-.}"
  local artifacts_raw="${INPUT_ARTIFACTS_DIR:-.}"
  local digest cache_restore_id restore_cache

  digest=$(sha256_hex "$root_raw")
  cache_restore_id=$(canonical_root_id "$root_raw")

  restore_cache="true"
  case ",${FALLOW_ACTION_RESTORED_CACHE_ROOTS:-}," in
    *,"${cache_restore_id}",*)
      restore_cache="false"
      ;;
  esac

  if is_safe_rel_path "$root_raw" && is_safe_rel_path "$artifacts_raw"; then
    local norm_root norm_art cache_dir
    norm_root=$(normalize_rel_path "$root_raw")
    norm_art=$(normalize_rel_path "$artifacts_raw")
    if [ "$norm_root" = "." ]; then
      cache_dir=".fallow"
    else
      cache_dir="${norm_root}/.fallow"
    fi
    if [ "$norm_art" = "$cache_dir" ] || [[ "$norm_art" == "${cache_dir}/"* ]]; then
      printf '::warning::artifacts-dir (%s) is inside the Fallow cache directory (%s). Move artifacts-dir outside .fallow so cache restores cannot overwrite reports.\n' \
        "$(escape_command_data "$artifacts_raw")" \
        "$(escape_command_data "$cache_dir")"
    fi
  fi

  printf 'root_digest=%s\n' "${digest:0:16}" >> "$GITHUB_OUTPUT"
  {
    printf 'cache_restore_id=%s\n' "$cache_restore_id"
    printf 'restore_cache=%s\n' "$restore_cache"
  } >> "$GITHUB_OUTPUT"

  if [ "${INPUT_MUTATION:-}" = "true" ]; then
    # shellcheck source=../../ci/scripts/mutation_common.sh
    source "$(dirname -- "${BASH_SOURCE[0]}")/../../ci/scripts/mutation_common.sh"
    printf 'mutation_digest=%s\n' "$(fallow_mutation_cache_digest "$root_raw")" >> "$GITHUB_OUTPUT"
  fi
}

record_restored_cache() {
  local restore_id="${FALLOW_CACHE_RESTORE_ID:-}"
  if [[ ! "$restore_id" =~ ^[0-9a-f]{16}$ ]]; then
    printf '::error::Invalid FALLOW_CACHE_RESTORE_ID.\n' >&2
    return 2
  fi

  local updated="" token existing="${FALLOW_ACTION_RESTORED_CACHE_ROOTS:-}"
  local IFS=','
  for token in $existing; do
    if [[ "$token" =~ ^[0-9a-f]{16}$ ]]; then
      case ",${updated}," in
        *,"${token}",*) ;;
        *) updated="${updated:+${updated},}${token}" ;;
      esac
    fi
  done
  case ",${updated}," in
    *,"${restore_id}",*) ;;
    *) updated="${updated:+${updated},}${restore_id}" ;;
  esac

  if [ -n "${GITHUB_ENV:-}" ]; then
    printf 'FALLOW_ACTION_RESTORED_CACHE_ROOTS=%s\n' "$updated" >> "$GITHUB_ENV"
  fi
}

case "${1:-prepare}" in
  prepare) prepare_cache_key ;;
  record) record_restored_cache ;;
  *)
    printf '::error::Unknown cache-key.sh mode: %s\n' "$(escape_command_data "$1")" >&2
    exit 2
    ;;
esac
