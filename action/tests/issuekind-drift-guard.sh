#!/usr/bin/env bash
# Check the VS Code diagnostic catalog against the rule table.
FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE="__unset__"

fallow_dead_code_source_rows() {
  local repo_root source_file
  repo_root="$(cd "$GUARD_DIR/../.." && pwd)"
  source_file="$repo_root/crates/types/src/finding_meta_results.rs"
  if [ ! -f "$source_file" ]; then
    return 1
  fi

  awk '
    /FindingResultMeta[[:space:]]*\{/ {
      in_meta = 1
      code = ""
      result_key = ""
      counts = ""
      next
    }
    in_meta && /code: "/ {
      line = $0
      sub(/^.*code: "/, "", line)
      sub(/".*$/, "", line)
      code = line
      next
    }
    in_meta && /result_key: "/ {
      line = $0
      sub(/^.*result_key: "/, "", line)
      sub(/".*$/, "", line)
      result_key = line
      next
    }
    in_meta && /counts_in_total: / {
      line = $0
      sub(/^.*counts_in_total: /, "", line)
      sub(/,.*/, "", line)
      counts = line
      next
    }
    in_meta && /^[[:space:]]*\},/ {
      if (code != "" && result_key != "" && counts != "") {
        print code "\t" result_key "\t" counts
      }
      in_meta = 0
      next
    }
  ' "$source_file"
}

fallow_dead_code_schema_rows() {
  if [ "$FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE" != "__unset__" ]; then
    printf '%s\n' "$FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE"
    [ -n "$FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE" ]
    return
  fi

  local repo_root bin rows target_dir
  repo_root="$(cd "$GUARD_DIR/../.." && pwd)"
  bin="${FALLOW_BIN:-}"
  if [ -z "$bin" ]; then
    # Cargo builds into $CARGO_TARGET_DIR when it is set, and into target/
    # of the repository when it is not. A relative value is relative to the
    # repository root, as in scripts/cargo-target.mjs.
    target_dir="${CARGO_TARGET_DIR:-}"
    case "$target_dir" in
      "" | /*) ;;
      *) target_dir="$repo_root/$target_dir" ;;
    esac
    for cand in ${target_dir:+"$target_dir/debug/fallow" "$target_dir/release/fallow"} \
      "$repo_root/target/debug/fallow" "$repo_root/target/release/fallow"; do
      if [ -x "$cand" ]; then bin="$cand"; break; fi
    done
  fi

  rows=""
  if [ -n "$bin" ] && [ -x "$bin" ] && command -v jq > /dev/null 2>&1; then
    rows="$("$bin" schema 2>/dev/null \
      | jq -r '
        [.rules[] | select(.command == "dead-code")] as $rows
        | if (($rows | length) > 0 and all($rows[]; has("result_key") and has("counts_in_total") and has("summary_label") and has("summary_docs_anchor"))) then
            $rows[] | [
              .id,
              (.result_key // ""),
              (.counts_in_total | tostring),
              (.summary_label // ""),
              (.summary_docs_anchor // "")
            ] | @tsv
          else
            empty
          end
      ' 2>/dev/null)"
  fi

  if [ -z "$rows" ]; then
    rows="$(fallow_dead_code_source_rows 2>/dev/null)"
  fi

  FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE="$rows"
  printf '%s\n' "$rows"
  [ -n "$rows" ]
}

issuekind_schema_field() {
  local id="$1" field="$2" rows row_id row_key row_counts row_label row_anchor
  rows="$(fallow_dead_code_schema_rows)" || return 1
  while IFS=$'\t' read -r row_id row_key row_counts row_label row_anchor; do
    [ -z "$row_id" ] && continue
    if [ "$row_id" != "$id" ]; then
      continue
    fi
    case "$field" in
      result_key) printf '%s\n' "$row_key" ;;
      counts_in_total) printf '%s\n' "$row_counts" ;;
      summary_label) printf '%s\n' "$row_label" ;;
      summary_docs_anchor) printf '%s\n' "$row_anchor" ;;
      *) return 1 ;;
    esac
    return 0
  done <<< "$rows"
  return 1
}

issuekind_json_key() {
  local key counts
  if key="$(issuekind_schema_field "$1" result_key)"; then
    counts="$(issuekind_schema_field "$1" counts_in_total || true)"
    if [ "$counts" = "true" ] && [ -n "$key" ]; then
      printf '%s\n' "$key"
      return 0
    fi
    # `missing-suppression-reason` is a distinct rule identity for SARIF,
    # CodeClimate, severity, and audit attribution, but the JSON payload keeps
    # those rows in the shared stale_suppressions result array.
    if [ "$1" = "missing-suppression-reason" ]; then
      printf '%s\n' "stale_suppressions"
      return 0
    fi
    return 1
  fi
  return 1
}

# Map a canonical kebab id to the VS Code diagnostic CODE that filters it in
# DIAGNOSTIC_CATEGORIES. Mostly identity (the diagnostic code equals the rule
# id), except the boundary family: the LSP deliberately emits boundary-coverage
# and boundary-call-violation findings under the single `boundary-violation`
# diagnostic code, so one catalog entry filters all three and the two sub-kinds
# do not get their own. Used only by the VS Code catalog check.
issuekind_diagnostic_code() {
  case "$1" in
    boundary-coverage | boundary-call-violation) echo "boundary-violation" ;;
    *) echo "$1" ;;
  esac
}

# Resolve the canonical dead-code id list. Prefer `fallow schema` so the set is
# command-tagged; fall back to the checked-in result metadata table so shell-only
# guard runs still gate every counted serialized result key.
fallow_dead_code_ids() {
  local rows row_id _row_key _row_counts _row_label _row_anchor
  if rows="$(fallow_dead_code_schema_rows)" && [ -n "$rows" ]; then
    echo "__SOURCE__ fallow schema or finding_meta.rs result metadata" >&2
    while IFS=$'\t' read -r row_id _row_key _row_counts _row_label _row_anchor; do
      [ -n "$row_id" ] && printf '%s\n' "$row_id"
    done <<< "$rows"
    return 0
  fi
  return 1
}

assert_issuekind_vscode_category_coverage() {
  local label="$1" ts_file="$2"
  local ts_src ids id code key wiring_file wiring_src missing=() missing_wiring=() skipped=() unmapped=()

  if [ ! -f "$ts_file" ]; then
    fail "$label: surface file present" "missing file: $ts_file"
    return
  fi
  ts_src="$(cat "$ts_file")"
  wiring_file="$(cd "$GUARD_DIR/../.." && pwd)/editors/vscode/test/deadCodeKindDrift.test.ts"
  if [ ! -f "$wiring_file" ]; then
    fail "$label: VS Code wiring test present" "missing file: $wiring_file"
    return
  fi
  wiring_src="$(cat "$wiring_file")"
  FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE=$(fallow_dead_code_schema_rows) || return 1
  ids="$(fallow_dead_code_ids 2>/dev/null)"

  if [ -z "$ids" ]; then
    fail "$label: canonical Rule set resolved" "no dead-code ids derived"
    return
  fi

  while IFS= read -r id; do
    [ -z "$id" ] && continue
    # Reuse the json-key map purely to classify dead-code vs non-dead-code: a
    # successful mapping means a dead-code kind (must be in the catalog); a
    # failed one is a non-dead-code kind carried by other catalogs.
    if ! key="$(issuekind_json_key "$id")"; then
      # prop-drilling / thin-wrapper / duplicate-prop-shape are dead-code-tagged
      # but CLI/JSON-only advisory health signals the LSP does not emit, so they
      # carry no diagnostic CODE in DIAGNOSTIC_CATEGORIES (same treatment as the
      # complexity / coverage-gap non-catalog kinds).
      case "$id" in
        security-* | code-duplication | complexity | coverage-gap | feature-flag | prop-drilling | thin-wrapper | duplicate-prop-shape)
          skipped+=("$id") ;;
        *) unmapped+=("$id") ;;
      esac
      continue
    fi
    # deprecated-export-in-use has no editor surface in v1: TypeScript already
    # strikes deprecated names through in the editor, so the LSP does not emit
    # it and DIAGNOSTIC_CATEGORIES does not carry it.
    if [ "$id" = "deprecated-export-in-use" ]; then
      skipped+=("$id")
      continue
    fi
    if ! grep -qE "field: \"${key}\"" <<< "$wiring_src"; then
      missing_wiring+=("$id -> $key")
    fi
    if [ "$id" = "missing-suppression-reason" ]; then
      skipped+=("$id")
      continue
    fi
    # The catalog carries each kind under its diagnostic CODE (the boundary
    # family collapses to boundary-violation); the quotes bound the match so
    # "unused-file" never matches "unused-files".
    code="$(issuekind_diagnostic_code "$id")"
    if grep -qE "\"${code}\"" <<< "$ts_src"; then
      continue
    fi
    missing+=("$id -> code \"$code\"")
  done <<< "$ids"

  if [ "${#skipped[@]}" -gt 0 ]; then
    echo "    (skipped non-dead-code kinds, carried by other catalogs: ${skipped[*]})"
  fi

  if [ "${#unmapped[@]}" -gt 0 ]; then
    fail "$label: every dead-code Rule has a JSON key mapping" \
      "no mapping for: ${unmapped[*]} (add to issuekind_json_key)"
    return
  fi

  if [ "${#missing[@]}" -gt 0 ]; then
    fail "$label: every dead-code Rule appears in DIAGNOSTIC_CATEGORIES" \
      "absent diagnostic code(s): ${missing[*]} (add to editors/vscode/src/generated/rules.ts via codegen)"
    return
  fi

  if [ "${#missing_wiring[@]}" -gt 0 ]; then
    fail "$label: every counted dead-code result key is covered by VS Code wiring tests" \
      "absent result key(s): ${missing_wiring[*]} (add to editors/vscode/test/deadCodeKindDrift.test.ts)"
    return
  fi

  pass "$label: every dead-code Rule appears in DIAGNOSTIC_CATEGORIES"
}
