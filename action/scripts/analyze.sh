#!/usr/bin/env bash
# Disable errexit — composite action runners inject -e via the shell
# invocation, but this script handles errors explicitly with if-guards.
set +e -o pipefail

# shellcheck source=artifacts.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/artifacts.sh"
# shellcheck source=workflow-command.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/workflow-command.sh"

# Run fallow analysis with CLI argument construction (deduped)
# Env contract: provided by the composite action. action.yml is the
#   authoritative input surface; each INPUT_* variable maps 1:1 to an action
#   input, plus workflow-context variables (PR_BASE_SHA, EVENT_NAME) wired in
#   this script's step env block.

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

# `count_noun 1 issue issues` prints "1 issue"; any other count takes the
# plural.
count_noun() {
  if [ "$1" = "1" ]; then
    printf '%s %s' "$1" "$2"
  else
    printf '%s %s' "$1" "$3"
  fi
}

# Run jq and keep its stderr in the step log. Every envelope read in this
# script discarded it, so a truncated or unreadable `fallow-results.json` read
# as "no findings": jq wrote the cause to stderr and the caller saw an empty
# value. Only stdout is captured by a command substitution, so the replay is
# safe inside one. jq is silent on success.
jq_debug() {
  local error_file status
  error_file=$(mktemp)
  jq "$@" 2> "$error_file"
  status=$?
  replay_stderr_as_debug "$error_file" "jq"
  return $status
}

normalize_changed_path() {
  local path=$1
  local root="${INPUT_ROOT:-.}"

  path="${path#./}"
  root="${root#./}"

  if [ "$root" != "." ] && [[ "$path" == "$root/"* ]]; then
    path="${path#"$root/"}"
  fi

  printf '%s\n' "$path"
}

# --- Shared argument building functions ---
# Uses global ARGS array (avoids bash nameref compatibility issues)

# Issue-type filter flags this script added, recorded so the stale-baseline
# gate's unscoped re-run can remove exactly what the action put in.
ISSUE_TYPE_FLAGS=()

# Version 4 input names. `only-analyses` and `skip-analyses` replace `only` and
# `skip`, and `findings-gate` replaces `fail-on-issues`. The action passes
# `dupes` for the version 4 name `duplication`, so every v3 binary accepts it.
v4_analyses() {
  local name out="" names
  IFS=',' read -ra names <<< "$1"
  for name in "${names[@]}"; do
    name="$(echo "$name" | xargs)"
    [ "$name" = "duplication" ] && name="dupes"
    out="${out:+${out},}${name}"
  done
  printf '%s' "$out"
}
if [ -n "${INPUT_ONLY_ANALYSES:-}" ]; then
  if [ -n "${INPUT_ONLY:-}" ]; then
    printf '%s\n' "::error::Set only-analyses or only, not both. only-analyses is the version 4 name of only."
    exit 2
  fi
  INPUT_ONLY=$(v4_analyses "$INPUT_ONLY_ANALYSES")
fi
if [ -n "${INPUT_SKIP_ANALYSES:-}" ]; then
  if [ -n "${INPUT_SKIP:-}" ]; then
    printf '%s\n' "::error::Set skip-analyses or skip, not both. skip-analyses is the version 4 name of skip."
    exit 2
  fi
  INPUT_SKIP=$(v4_analyses "$INPUT_SKIP_ANALYSES")
fi
if [ "${INPUT_FINDINGS_GATE:-}" = "false" ] && [ "${INPUT_FAIL_ON_FINDINGS:-}" = "true" ]; then
  echo "::error::Enable findings-gate to use fail-on-findings."
  exit 2
fi
if [ -n "${INPUT_FINDINGS_GATE:-}" ]; then
  INPUT_FAIL_ON_ISSUES="$INPUT_FINDINGS_GATE"
elif [ "${INPUT_COMMAND:-}" = "audit" ] && [ "${INPUT_FAIL_ON_FINDINGS:-}" = "true" ]; then
  INPUT_FAIL_ON_ISSUES="true"
fi

# Add `--only-rules` or `--skip-rules` for the dead-code and architecture
# commands. The value goes in one argument so that the stale-baseline gate can
# drop it as one issue-type filter.
add_rule_list_args() {
  local only=${INPUT_ONLY_RULES:-} skip=${INPUT_SKIP_RULES:-}
  only=${only// /}
  skip=${skip// /}
  [ -z "$only$skip" ] && return 0
  if [ -n "$only" ] && [ -n "$skip" ]; then
    printf '%s\n' "::error::Set only-rules or skip-rules, not both."
    exit 2
  fi
  if [ -n "${INPUT_ISSUE_TYPES:-}" ]; then
    printf '%s\n' "::error::Set only-rules or skip-rules instead of issue-types, not together. Version 4 removes issue-types."
    exit 2
  fi
  local flag
  if [ -n "$only" ]; then flag="--only-rules=${only}"; else flag="--skip-rules=${skip}"; fi
  ARGS+=("$flag")
  ISSUE_TYPE_FLAGS+=("$flag")
}

build_common_args() {
  local format=${1:-json}

  ARGS=(--root "$INPUT_ROOT" --quiet --format "$format")
  if [ "$INPUT_COMMAND" != "fix" ]; then
    [ "${INPUT_FAIL_ON_FINDINGS:-}" = "true" ] && ARGS+=(--fail-on-findings)
    [ "${INPUT_FINDINGS_GATE:-}" = "false" ] && ARGS+=(--no-findings-gate)
  fi
  [ -n "$INPUT_COMMAND" ] && ARGS=("$INPUT_COMMAND" "${ARGS[@]}")

  [ -n "${INPUT_CONFIG:-}" ] && ARGS+=(--config "$INPUT_CONFIG")
  [ "${INPUT_PRODUCTION:-}" = "true" ] && ARGS+=(--production)
  if [ -z "$INPUT_COMMAND" ]; then
    [ "${INPUT_PRODUCTION_DEAD_CODE:-}" = "true" ] && ARGS+=(--production-dead-code)
    [ "${INPUT_PRODUCTION_HEALTH:-}" = "true" ] && ARGS+=(--production-health)
    [ "${INPUT_PRODUCTION_DUPES:-}" = "true" ] && ARGS+=(--production-dupes)
  fi
  [ -n "${INPUT_CHANGED_SINCE:-}" ] && ARGS+=(--changed-since "$INPUT_CHANGED_SINCE")
  [ -n "${INPUT_BASELINE:-}" ] && ARGS+=(--baseline "$INPUT_BASELINE")
  [ -n "${INPUT_SAVE_BASELINE:-}" ] && ARGS+=(--save-baseline "$INPUT_SAVE_BASELINE")
  [ -n "${INPUT_WORKSPACE:-}" ] && ARGS+=(--workspace "$INPUT_WORKSPACE")
  [ -n "${INPUT_CHANGED_WORKSPACES:-}" ] && ARGS+=(--changed-workspaces "$INPUT_CHANGED_WORKSPACES")
  [ "${INPUT_NO_CACHE:-}" = "true" ] && ARGS+=(--no-cache)
  [ -n "${INPUT_THREADS:-}" ] && ARGS+=(--threads "$INPUT_THREADS")
  if [ "${INPUT_TYPE_AWARE:-}" = "true" ]; then
    ARGS+=(--type-aware)
    if [ -n "${INPUT_TYPE_AWARE_PROJECTS:-}" ]; then
      IFS=',' read -ra TYPE_AWARE_PROJECTS <<< "$INPUT_TYPE_AWARE_PROJECTS"
      for project in "${TYPE_AWARE_PROJECTS[@]}"; do
        [ -n "$project" ] && ARGS+=(--type-aware-project "$project")
      done
    fi
    [ -n "${INPUT_TYPE_AWARE_REQUIRE:-}" ] && \
      ARGS+=(--type-aware-require "$INPUT_TYPE_AWARE_REQUIRE")
  elif [ "${INPUT_TYPE_AWARE:-}" = "false" ] && [ "${HAS_NO_TYPE_AWARE:-false}" = "true" ]; then
    # Explicit opt-out overrides a config-enabled typeAware, keeping the run
    # syntactic even though the sidecar was not provisioned (#2107). The
    # 'auto' default adds no flag: the project config drives the analysis.
    # Gated on binary support so older CLIs keep their previous behavior.
    ARGS+=(--no-type-aware)
  fi

  if [ -z "$INPUT_COMMAND" ]; then
    [ -n "${INPUT_ONLY:-}" ] && ARGS+=(--only "$INPUT_ONLY")
    [ -n "${INPUT_SKIP:-}" ] && ARGS+=(--skip "$INPUT_SKIP")
  fi
}

build_command_args() {
  local include_top=${1:-true}

  case "$INPUT_COMMAND" in
    dead-code|check)
      if [ "${INPUT_FORMAT:-}" = "sarif" ] && [ "${HAS_SARIF_FILE:-false}" = "true" ]; then
        ARGS+=(--sarif-file "$SARIF_FILE")
      fi
      if [ -n "${INPUT_ISSUE_TYPES:-}" ]; then
        IFS=',' read -ra TYPES <<< "$INPUT_ISSUE_TYPES"
        for t in "${TYPES[@]}"; do
          t="$(echo "$t" | xargs)"
          ARGS+=("--${t}")
          # An issue-type filter narrows the run, which stands the
          # stale-baseline gate down. Remember the exact flags so the gate's
          # own unscoped re-run can drop them again.
          ISSUE_TYPE_FLAGS+=("--${t}")
        done
      fi
      add_rule_list_args
      [ "${INPUT_INCLUDE_ENTRY_EXPORTS:-}" = "true" ] && ARGS+=(--include-entry-exports)
      [ "${INPUT_FAIL_ON_REGRESSION:-}" = "true" ] && ARGS+=(--fail-on-regression)
      [ -n "${INPUT_TOLERANCE:-}" ] && [ "${INPUT_TOLERANCE:-}" != "0" ] && ARGS+=(--tolerance "$INPUT_TOLERANCE")
      [ -n "${INPUT_REGRESSION_BASELINE:-}" ] && ARGS+=(--regression-baseline "$INPUT_REGRESSION_BASELINE")
      [ -n "${INPUT_SAVE_REGRESSION_BASELINE:-}" ] && ARGS+=(--save-regression-baseline "$INPUT_SAVE_REGRESSION_BASELINE")
      ;;
    architecture)
      # Same analysis as dead-code, with its own `architecture` envelope. The
      # issue-types values are the
      # architecture filters (cycles, boundaries, policy). The command has no
      # unused-export filter, so include-entry-exports does not apply.
      if [ "${INPUT_FORMAT:-}" = "sarif" ] && [ "${HAS_SARIF_FILE:-false}" = "true" ]; then
        ARGS+=(--sarif-file "$SARIF_FILE")
      fi
      if [ -n "${INPUT_ISSUE_TYPES:-}" ]; then
        IFS=',' read -ra TYPES <<< "$INPUT_ISSUE_TYPES"
        for t in "${TYPES[@]}"; do
          t="$(echo "$t" | xargs)"
          case "$t" in
            cycles|boundaries|policy) ;;
            *)
              printf '%s\n' "::error::Invalid issue-types value for the architecture command: '${t}'. Valid values: cycles, boundaries, policy."
              exit 2
              ;;
          esac
          ARGS+=("--${t}")
          ISSUE_TYPE_FLAGS+=("--${t}")
        done
      fi
      add_rule_list_args
      [ "${INPUT_FAIL_ON_REGRESSION:-}" = "true" ] && ARGS+=(--fail-on-regression)
      [ -n "${INPUT_TOLERANCE:-}" ] && [ "${INPUT_TOLERANCE:-}" != "0" ] && ARGS+=(--tolerance "$INPUT_TOLERANCE")
      [ -n "${INPUT_REGRESSION_BASELINE:-}" ] && ARGS+=(--regression-baseline "$INPUT_REGRESSION_BASELINE")
      [ -n "${INPUT_SAVE_REGRESSION_BASELINE:-}" ] && ARGS+=(--save-regression-baseline "$INPUT_SAVE_REGRESSION_BASELINE")
      ;;
    dupes)
      ARGS+=(--mode "${INPUT_DUPES_MODE:-mild}")
      [ -n "${INPUT_MIN_TOKENS:-}" ] && ARGS+=(--min-tokens "$INPUT_MIN_TOKENS")
      [ -n "${INPUT_MIN_LINES:-}" ] && ARGS+=(--min-lines "$INPUT_MIN_LINES")
      [ -n "${INPUT_THRESHOLD:-}" ] && ARGS+=(--threshold "$INPUT_THRESHOLD")
      [ "${INPUT_SKIP_LOCAL:-}" = "true" ] && ARGS+=(--skip-local)
      [ "${INPUT_CROSS_LANGUAGE:-}" = "true" ] && ARGS+=(--cross-language)
      [ "${INPUT_IGNORE_IMPORTS:-}" = "true" ] && ARGS+=(--ignore-imports)
      [ "$include_top" = "true" ] && [ -n "${INPUT_TOP:-}" ] && ARGS+=(--top "$INPUT_TOP")
      ;;
    health)
      [ -n "${INPUT_MAX_CYCLOMATIC:-}" ] && ARGS+=(--max-cyclomatic "$INPUT_MAX_CYCLOMATIC")
      [ -n "${INPUT_MAX_COGNITIVE:-}" ] && ARGS+=(--max-cognitive "$INPUT_MAX_COGNITIVE")
      [ -n "${INPUT_MAX_CRAP:-}" ] && ARGS+=(--max-crap "$INPUT_MAX_CRAP")
      [ -n "${INPUT_MAX_FILE_LINES:-}" ] && ARGS+=(--max-file-lines "$INPUT_MAX_FILE_LINES")
      [ -n "${INPUT_COVERAGE:-}" ] && ARGS+=(--coverage "$INPUT_COVERAGE")
      [ -n "${INPUT_PRODUCTION_COVERAGE:-}" ] && ARGS+=(--runtime-coverage "$INPUT_PRODUCTION_COVERAGE")
      [ -n "${INPUT_COVERAGE_ROOT:-}" ] && ARGS+=(--coverage-root "$INPUT_COVERAGE_ROOT")
      [ -n "${INPUT_MIN_INVOCATIONS_HOT:-}" ] && ARGS+=(--min-invocations-hot "$INPUT_MIN_INVOCATIONS_HOT")
      [ -n "${INPUT_MIN_OBSERVATION_VOLUME:-}" ] && ARGS+=(--min-observation-volume "$INPUT_MIN_OBSERVATION_VOLUME")
      [ -n "${INPUT_LOW_TRAFFIC_THRESHOLD:-}" ] && ARGS+=(--low-traffic-threshold "$INPUT_LOW_TRAFFIC_THRESHOLD")
      [ "$include_top" = "true" ] && [ -n "${INPUT_TOP:-}" ] && ARGS+=(--top "$INPUT_TOP")
      [ -n "${INPUT_SORT:-}" ] && ARGS+=(--sort "$INPUT_SORT")
      [ "${INPUT_SCORE:-}" = "true" ] && ARGS+=(--score)
      [ "${INPUT_FILE_SCORES:-}" = "true" ] && ARGS+=(--file-scores)
      [ "${INPUT_HOTSPOTS:-}" = "true" ] && ARGS+=(--hotspots)
      [ "${INPUT_TARGETS:-}" = "true" ] && ARGS+=(--targets)
      [ "${INPUT_COMPLEXITY:-}" = "true" ] && ARGS+=(--complexity)
      [ -n "${INPUT_SINCE:-}" ] && ARGS+=(--since "$INPUT_SINCE")
      [ -n "${INPUT_MIN_COMMITS:-}" ] && ARGS+=(--min-commits "$INPUT_MIN_COMMITS")
      [ -n "${INPUT_MIN_SEVERITY:-}" ] && ARGS+=(--min-severity "$INPUT_MIN_SEVERITY")
      if [ -n "${INPUT_MIN_SCORE:-}" ]; then
        ARGS+=(--min-score "$INPUT_MIN_SCORE")
        # `--min-score` implies `--score`, which is a section selector: without
        # this the envelope carries the score and nothing else, and the
        # annotations, the SARIF upload and the pull-request comment all render
        # empty. Only when the caller selected no health section of their own.
        if [ "${INPUT_COMPLEXITY:-}" != "true" ] && [ "${INPUT_FILE_SCORES:-}" != "true" ] \
          && [ "${INPUT_HOTSPOTS:-}" != "true" ] && [ "${INPUT_TARGETS:-}" != "true" ]; then
          ARGS+=(--complexity)
        fi
      fi
      if [ -n "${INPUT_SAVE_SNAPSHOT:-}" ]; then
        if [ "$INPUT_SAVE_SNAPSHOT" = "true" ]; then
          ARGS+=(--save-snapshot)
        else
          ARGS+=(--save-snapshot "$INPUT_SAVE_SNAPSHOT")
        fi
      fi
      [ "${INPUT_TREND:-}" = "true" ] && ARGS+=(--trend)
      ;;
    audit)
      [ "${INPUT_PRODUCTION_DEAD_CODE:-}" = "true" ] && ARGS+=(--production-dead-code)
      [ "${INPUT_PRODUCTION_HEALTH:-}" = "true" ] && ARGS+=(--production-health)
      [ "${INPUT_PRODUCTION_DUPES:-}" = "true" ] && ARGS+=(--production-dupes)
      [ -n "${INPUT_DEAD_CODE_BASELINE:-}" ] && ARGS+=(--dead-code-baseline "$INPUT_DEAD_CODE_BASELINE")
      [ -n "${INPUT_HEALTH_BASELINE:-}" ] && ARGS+=(--health-baseline "$INPUT_HEALTH_BASELINE")
      [ -n "${INPUT_DUPES_BASELINE:-}" ] && ARGS+=(--dupes-baseline "$INPUT_DUPES_BASELINE")
      [ -n "${INPUT_MAX_CRAP:-}" ] && ARGS+=(--max-crap "$INPUT_MAX_CRAP")
      [ -n "${INPUT_COVERAGE:-}" ] && ARGS+=(--coverage "$INPUT_COVERAGE")
      [ -n "${INPUT_COVERAGE_ROOT:-}" ] && ARGS+=(--coverage-root "$INPUT_COVERAGE_ROOT")
      [ -n "${INPUT_GATE:-}" ] && ARGS+=(--gate "$INPUT_GATE")
      [ -n "${INPUT_WORSENED:-}" ] && ARGS+=(--worsened "$INPUT_WORSENED")
      [ "${INPUT_INCLUDE_ENTRY_EXPORTS:-}" = "true" ] && ARGS+=(--include-entry-exports)
      [ -n "${INPUT_ONLY:-}" ] && ARGS+=(--only "$INPUT_ONLY")
      [ -n "${INPUT_SKIP:-}" ] && ARGS+=(--skip "$INPUT_SKIP")
      ;;
    security)
      [ -n "${INPUT_SECURITY_GATE:-}" ] && ARGS+=(--gate "$INPUT_SECURITY_GATE")
      ;;
    fix)
      if [ "${INPUT_DRY_RUN:-}" = "true" ]; then
        ARGS+=(--dry-run)
      else
        ARGS+=(--yes)
      fi
      ;;
    "")
      if [ "${INPUT_FORMAT:-}" = "sarif" ] && [ "${HAS_SARIF_FILE:-false}" = "true" ]; then
        ARGS+=(--sarif-file "$SARIF_FILE")
      fi
      # The bare run never forwarded the threshold, so `duplication-threshold`
      # could not appear in its envelope and the input was inert on the default
      # command (issue #2681). GitLab already forwards it here.
      [ -n "${INPUT_THRESHOLD:-}" ] && ARGS+=(--dupes-threshold "$INPUT_THRESHOLD")
      [ "${INPUT_SCORE:-}" = "true" ] && ARGS+=(--score)
      [ "${INPUT_TREND:-}" = "true" ] && ARGS+=(--trend)
      if [ -n "${INPUT_SAVE_SNAPSHOT:-}" ]; then
        if [ "$INPUT_SAVE_SNAPSHOT" = "true" ]; then
          ARGS+=(--save-snapshot)
        else
          ARGS+=(--save-snapshot "$INPUT_SAVE_SNAPSHOT")
        fi
      fi
      [ "${INPUT_FAIL_ON_REGRESSION:-}" = "true" ] && ARGS+=(--fail-on-regression)
      [ -n "${INPUT_TOLERANCE:-}" ] && [ "${INPUT_TOLERANCE:-}" != "0" ] && ARGS+=(--tolerance "$INPUT_TOLERANCE")
      [ -n "${INPUT_REGRESSION_BASELINE:-}" ] && ARGS+=(--regression-baseline "$INPUT_REGRESSION_BASELINE")
      [ -n "${INPUT_SAVE_REGRESSION_BASELINE:-}" ] && ARGS+=(--save-regression-baseline "$INPUT_SAVE_REGRESSION_BASELINE")
      [ -n "${INPUT_COVERAGE:-}" ] && ARGS+=(--coverage "$INPUT_COVERAGE")
      [ -n "${INPUT_COVERAGE_ROOT:-}" ] && ARGS+=(--coverage-root "$INPUT_COVERAGE_ROOT")
      # On the bare run `--baseline` holds the dead-code baseline only. Health
      # and duplication read their baselines through their own flags.
      [ -n "${INPUT_HEALTH_BASELINE:-}" ] && ARGS+=(--health-baseline "$INPUT_HEALTH_BASELINE")
      [ -n "${INPUT_DUPES_BASELINE:-}" ] && ARGS+=(--dupes-baseline "$INPUT_DUPES_BASELINE")
      ;;
  esac
}

# --- Validation ---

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
  # The per-analysis baselines reach workflow commands on the runs that read
  # them: audit reads all three, the bare run reads health and dupes. Other
  # commands ignore these inputs, so they are not checked there.
  local name value
  for name in dead-code-baseline health-baseline dupes-baseline; do
    case "${INPUT_COMMAND:-}:${name}" in
      audit:*|:health-baseline|:dupes-baseline) ;;
      *) continue ;;
    esac
    case "$name" in
      dead-code-baseline) value="${INPUT_DEAD_CODE_BASELINE:-}" ;;
      health-baseline) value="${INPUT_HEALTH_BASELINE:-}" ;;
      dupes-baseline) value="${INPUT_DUPES_BASELINE:-}" ;;
    esac
    if contains_ascii_control "$value"; then
      printf '%s\n' "::error::${name} must not contain ASCII control characters"
      exit 2
    fi
  done
}

# True when the run reads a per-analysis baseline beside the `baseline` input:
# the bare run reads `health-baseline` and `dupes-baseline`, or the `health`
# and `dupes` keys of the `baselines` config section.
# A flag in the `args` input counts too: the run then loads the baseline,
# although this script never sees its path.
bare_run_has_section_baseline() {
  [ -z "${INPUT_COMMAND:-}" ] || return 1
  [ -n "${RESOLVED_HEALTH_BASELINE:-}" ] || [ -n "${RESOLVED_DUPES_BASELINE:-}" ] \
    || bare_section_flag_in_args health || bare_section_flag_in_args dupes
}

# True when the `args` input passes `--<label>-baseline` itself.
bare_section_flag_in_args() {
  args_have_flag "${1}-baseline"
}

# The key of the `baselines` config section that a command reads.
baseline_config_key() {
  case "$1" in
    ""|dead-code|check|architecture) printf 'deadCode' ;;
    health) printf 'health' ;;
    dupes) printf 'dupes' ;;
  esac
}

# True when the bare run skips the named analysis through the `only` or `skip`
# input, or through `--only` or `--skip` in `args`. The CLI reads no config
# baseline for a skipped analysis.
bare_run_skips() {
  local name=$1 only skip
  only=$(printf '%s,%s' "${INPUT_ONLY:-}" "$(args_flag_values only | tr '\n' ',')")
  skip=$(printf '%s,%s' "${INPUT_SKIP:-}" "$(args_flag_values skip | tr '\n' ',')")
  only=${only// /}
  skip=${skip// /}
  if [ -n "${only//,/}" ]; then
    case ",${only}," in
      *",${name},"*) return 1 ;;
      *) return 0 ;;
    esac
  fi
  case ",${skip}," in
    *",${name},"*) return 0 ;;
  esac
  return 1
}

# A config path reaches workflow commands, so it gets the same check as the
# baseline inputs.
reject_config_control() {
  local key=$1 value=$2
  if contains_ascii_control "$value"; then
    printf '%s\n' "::error::baselines.${key} in the config must not contain ASCII control characters"
    exit 2
  fi
}

# A config path is relative to the project root. The step outputs and the log
# lines name it relative to the workspace, like the baseline inputs.
config_path_from_workspace() {
  local path=$1 root="${INPUT_ROOT:-.}"
  root="${root%/}"
  case "$path" in
    ""|/*) printf '%s' "$path" ;;
    *)
      if [ -z "$root" ] || [ "$root" = "." ]; then
        printf '%s' "$path"
      else
        printf '%s/%s' "${root#./}" "$path"
      fi
      ;;
  esac
}

# The baseline of each analysis that the run reads: an input, else the key of
# the `baselines` config section. A flag in `args` wins over the config, and
# this script does not know its path, so the value then stays empty.
# RESOLVED_BASELINE describes the `baseline` input: the baseline of the
# command, or the dead-code baseline of the bare run.
resolve_run_baselines() {
  local key saves=""
  RESOLVED_BASELINE="${INPUT_BASELINE:-}"
  RESOLVED_HEALTH_BASELINE=""
  RESOLVED_DUPES_BASELINE=""
  key=$(baseline_config_key "${INPUT_COMMAND:-}")
  if [ -z "$RESOLVED_BASELINE" ] && [ -n "$key" ] && ! args_have_flag baseline \
      && { [ -n "${INPUT_COMMAND:-}" ] || ! bare_run_skips dead-code; }; then
    run_saves_baseline && saves=saves
    load_config_baselines || true
    RESOLVED_BASELINE=$(config_path_from_workspace "$(config_baseline_for_run "$key" "$saves")")
    reject_config_control "$key" "$RESOLVED_BASELINE"
  fi
  [ -z "${INPUT_COMMAND:-}" ] || return 0
  RESOLVED_HEALTH_BASELINE="${INPUT_HEALTH_BASELINE:-}"
  if [ -z "$RESOLVED_HEALTH_BASELINE" ] && ! bare_section_flag_in_args health \
      && ! bare_run_skips health; then
    load_config_baselines || true
    RESOLVED_HEALTH_BASELINE=$(config_path_from_workspace "$(config_baseline_for_run health)")
    reject_config_control health "$RESOLVED_HEALTH_BASELINE"
  fi
  RESOLVED_DUPES_BASELINE="${INPUT_DUPES_BASELINE:-}"
  if [ -z "$RESOLVED_DUPES_BASELINE" ] && ! bare_section_flag_in_args dupes \
      && ! bare_run_skips dupes; then
    load_config_baselines || true
    RESOLVED_DUPES_BASELINE=$(config_path_from_workspace "$(config_baseline_for_run dupes)")
    reject_config_control dupes "$RESOLVED_DUPES_BASELINE"
  fi
}

validate_action_scalars

case "$INPUT_COMMAND" in
  ""|dead-code|check|architecture|dupes|health|audit|security|fix) ;;
  *) echo "::error::Invalid command: ${INPUT_COMMAND}. Must be dead-code, architecture, dupes, health, audit, security, fix, or empty (the combined run of dead-code, dupes and health)."; exit 2 ;;
esac
if [ "$INPUT_COMMAND" = "check" ]; then
  echo "::warning::The check command is deprecated. Use command dead-code." >&2
fi
if [[ "$INPUT_COMMAND" = "dead-code" || "$INPUT_COMMAND" = "check" ]]; then
  if [[ ",${INPUT_ISSUE_TYPES:-}," =~ ,[[:space:]]*circular-deps[[:space:]]*, ]]; then
    echo "::warning::The circular-deps selector is deprecated. Use command architecture with issue-types cycles." >&2
  fi
fi

if [ "$INPUT_COMMAND" = "audit" ] && { [ -n "${INPUT_BASELINE:-}" ] || [ -n "${INPUT_SAVE_BASELINE:-}" ]; }; then
  echo "::error::The audit command does not support the generic baseline/save-baseline inputs. Use dead-code-baseline, health-baseline, or dupes-baseline instead."
  exit 2
fi

# `--min-score` and `--min-severity` exist on `fallow health` only, so a gate
# configured on any other command would arm nothing and pass in silence. Reject
# it up front rather than after the run.
if [ -n "${INPUT_MIN_SCORE:-}" ] && [ "$INPUT_COMMAND" != "health" ]; then
  echo "::error::The min-score input applies to command: health only, and this run is '${INPUT_COMMAND:-the combined run}'. Remove it, or set command: health."
  exit 2
fi
if [ -n "${INPUT_MIN_SEVERITY:-}" ] && [ "$INPUT_COMMAND" != "health" ]; then
  echo "::error::The min-severity input applies to command: health only, and this run is '${INPUT_COMMAND:-the combined run}'. Remove it, or set command: health."
  exit 2
fi

# `--report-only` is mutually exclusive with both health gate flags, and a user
# reaching for it through args: would otherwise get a bare CLI usage error.
if [ -n "${INPUT_MIN_SCORE:-}${INPUT_MIN_SEVERITY:-}" ] \
  && printf '%s' "${INPUT_ARGS:-}" | grep -q -- '--report-only'; then
  echo "::error::--report-only in args: cannot be combined with the min-score or min-severity inputs; the CLI rejects the pair. Drop one."
  exit 2
fi

# `fallow audit` cannot judge a whole-project baseline, and the `baseline` input
# is already rejected for it above, so the pair is unreachable through the
# inputs. It is still reachable through `args`, where it buys a green run plus a
# note this script replays as `::debug::`. Grep for it the way the
# `--report-only` check above does.
if [ "$INPUT_COMMAND" = "audit" ] && printf '%s' "${INPUT_ARGS:-}" | grep -q -- '--fail-on-stale-baseline'; then
  echo "::error::--fail-on-stale-baseline in args: cannot apply to command: audit, which analyzes only the files that changed against its base and cannot judge a whole-project baseline. Run the gate on dead-code, dupes or health."
  exit 2
fi

case "$INPUT_COMMAND" in
  fix|audit|security) RESOLVED_BASELINE="${INPUT_BASELINE:-}" RESOLVED_HEALTH_BASELINE="" RESOLVED_DUPES_BASELINE="" ;;
  *) resolve_run_baselines ;;
esac

# The stale-baseline gate reads the analysis envelope, so it needs a baseline to
# judge and a command that reports one. Saying so here beats a silent pass.
if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ]; then
  if [ -z "${RESOLVED_BASELINE:-}" ] && ! args_have_flag baseline \
      && ! bare_run_has_section_baseline; then
    # A config that `fallow config` cannot read can still name a baseline. An
    # older binary rejects the `baselines` key there, so its error is the cause.
    if [ "$CONFIG_BASELINES_STATE" = "failed" ]; then
      printf '%s\n' "::error::fail-on-stale-baseline cannot tell whether the config names a baseline, because fallow config failed: ${CONFIG_BASELINES_ERROR}"
    elif [ -z "${INPUT_COMMAND:-}" ]; then
      echo "::error::fail-on-stale-baseline has no baseline to judge. Set the 'baseline', 'health-baseline' or 'dupes-baseline' input or the 'baselines' section of the config, or turn the gate off."
    else
      echo "::error::fail-on-stale-baseline has no baseline to judge. Set the 'baseline' input or the 'baselines' section of the config, or turn the gate off."
    fi
    exit 2
  fi
  case "$INPUT_COMMAND" in
    fix|security)
      echo "::error::The ${INPUT_COMMAND} command reports no baseline staleness, so fail-on-stale-baseline cannot apply. Run the gate on dead-code, dupes or health."
      exit 2
      ;;
  esac
fi

if [ "$INPUT_COMMAND" = "fix" ] && { [ -n "${INPUT_BASELINE:-}" ] || [ -n "${INPUT_SAVE_BASELINE:-}" ]; }; then
  echo "::error::The fix command does not load or save a baseline, so the baseline and save-baseline inputs have no effect. Remove them, or set command to dead-code, dupes, health, or empty (runs all)."
  exit 2
fi

# `--save-baseline` runs before the comparison, so a baseline that is re-saved
# to the path it is loaded from can never be stale and no gate on it can ever
# fire. Cheap to configure by accident, and silent without this line.
if [ -n "${INPUT_BASELINE:-}" ] && [ "${INPUT_BASELINE:-}" = "${INPUT_SAVE_BASELINE:-}" ]; then
  echo "::warning::fallow: baseline and save-baseline name the same file (${INPUT_BASELINE}). The run saves before it compares, so the baseline is rewritten from this run and can never report stale entries. Save to a different path, or drop save-baseline from the job that reads the baseline."
fi

# On the bare run `save-baseline` writes the dead-code baseline. When it names
# the file that `health-baseline` or `dupes-baseline` reads, the run replaces
# that baseline with a dead-code one, which then suppresses nothing.
if [ -z "${INPUT_COMMAND:-}" ] && [ -n "${INPUT_SAVE_BASELINE:-}" ]; then
  for section_input in health-baseline:INPUT_HEALTH_BASELINE dupes-baseline:INPUT_DUPES_BASELINE; do
    section_var=${section_input#*:}
    section_path=${!section_var:-}
    if [ "$section_path" = "${INPUT_SAVE_BASELINE}" ]; then
      echo "::warning::fallow: save-baseline and ${section_input%%:*} name the same file (${INPUT_SAVE_BASELINE}). On the bare run save-baseline writes the dead-code baseline, so this run replaces that file with a baseline it cannot read. Save to a different path."
    fi
  done
fi

if [ -n "${INPUT_GATE:-}" ] && [ "$INPUT_GATE" != "new-only" ] && [ "$INPUT_GATE" != "all" ]; then
  echo "::error::gate must be 'new-only' or 'all', got: ${INPUT_GATE}"; exit 2
fi
if [ -n "${INPUT_WORSENED:-}" ] && [ "$INPUT_WORSENED" != "warn" ] && [ "$INPUT_WORSENED" != "error" ] && [ "$INPUT_WORSENED" != "off" ]; then
  echo "::error::worsened must be 'warn', 'error' or 'off', got: ${INPUT_WORSENED}"; exit 2
fi
if [ -n "${INPUT_SECURITY_GATE:-}" ] && [ "$INPUT_SECURITY_GATE" != "new" ] && [ "$INPUT_SECURITY_GATE" != "newly-reachable" ]; then
  echo "::error::security-gate must be 'new' or 'newly-reachable', got: ${INPUT_SECURITY_GATE}"; exit 2
fi

for name_val in "min-tokens:${INPUT_MIN_TOKENS:-}" "min-lines:${INPUT_MIN_LINES:-}" \
               "max-cyclomatic:${INPUT_MAX_CYCLOMATIC:-}" "max-cognitive:${INPUT_MAX_COGNITIVE:-}" \
               "max-file-lines:${INPUT_MAX_FILE_LINES:-}" \
               "top:${INPUT_TOP:-}" "min-commits:${INPUT_MIN_COMMITS:-}" "threads:${INPUT_THREADS:-}" \
               "min-invocations-hot:${INPUT_MIN_INVOCATIONS_HOT:-}" "min-observation-volume:${INPUT_MIN_OBSERVATION_VOLUME:-}"; do
  name="${name_val%%:*}"; val="${name_val#*:}"
  if [ -n "$val" ] && ! [[ "$val" =~ ^[0-9]+$ ]]; then
    echo "::error::${name} must be a positive integer, got: ${val}"; exit 2
  fi
done
if [ -n "${INPUT_THRESHOLD:-}" ] && ! [[ "$INPUT_THRESHOLD" =~ ^[0-9]+\.?[0-9]*$ ]]; then
  echo "::error::threshold must be a number, got: ${INPUT_THRESHOLD}"; exit 2
fi

# The score is a 0-100 threshold, so the same numeric shape as the duplication
# one; a typo'd value would otherwise reach the CLI as a usage error late.
if [ -n "${INPUT_MIN_SCORE:-}" ] && ! [[ "$INPUT_MIN_SCORE" =~ ^[0-9]+\.?[0-9]*$ ]]; then
  echo "::error::min-score must be a number between 0 and 100, got: ${INPUT_MIN_SCORE}"
  exit 2
fi
# max-crap accepts floating-point values (e.g. 30.0, 45.5) because CRAP scores
# are non-integer. Use the same numeric regex as threshold.
if [ -n "${INPUT_MAX_CRAP:-}" ] && ! [[ "$INPUT_MAX_CRAP" =~ ^[0-9]+\.?[0-9]*$ ]]; then
  echo "::error::max-crap must be a non-negative number, got: ${INPUT_MAX_CRAP}"; exit 2
fi
if [ -n "${INPUT_LOW_TRAFFIC_THRESHOLD:-}" ] && ! [[ "$INPUT_LOW_TRAFFIC_THRESHOLD" =~ ^[0-9]+\.?[0-9]*$ ]]; then
  echo "::error::low-traffic-threshold must be a non-negative number, got: ${INPUT_LOW_TRAFFIC_THRESHOLD}"; exit 2
fi

# --- Change scope ---
# The scope step (scope.sh) resolves changed-since, the merge base, the changed
# files, the unified diff, artifacts-dir and the report probes before the
# mutation run, and exports them through $GITHUB_ENV. When that step did not
# run, resolve the scope here in the same way.
if [ -z "${FALLOW_SCOPE_CHANGED_SINCE+set}" ]; then
  fallow_scope_main
fi
INPUT_CHANGED_SINCE="${FALLOW_SCOPE_CHANGED_SINCE:-}"
# FALLOW_SCOPE_CHANGED_SINCE comes from $GITHUB_ENV, which the mutation step
# can reach, so validate it again before passing it to git or fallow.
validate_changed_since_value "$INPUT_CHANGED_SINCE" || exit 2
HAS_NATIVE_REPORT="${HAS_NATIVE_REPORT:-false}"

# The step env sets FALLOW_DIFF_FILE from the diff-file input, which hides the
# scope diff of $GITHUB_ENV. The scope step removes a stale scope diff before
# it runs, so the file exists only when that step made it for this job.
SCOPE_DIFF_FILE="$(fallow_scope_dir)/pr.diff"
if [ -z "${FALLOW_DIFF_FILE:-}" ] && [ -n "$INPUT_CHANGED_SINCE" ] && [ -s "$SCOPE_DIFF_FILE" ]; then
  FALLOW_DIFF_FILE="$SCOPE_DIFF_FILE"
fi
if [ -n "${FALLOW_DIFF_FILE:-}" ]; then
  export FALLOW_DIFF_FILE
fi

# --- Resolve artifact paths ---

# The value comes from $GITHUB_ENV, which the mutation step can reach, so it
# is validated again here.
ARTIFACTS_DIR="${FALLOW_ARTIFACTS_DIR:-.}"
fallow_scope_validate_artifacts_dir "$ARTIFACTS_DIR" || exit 2
prepare_artifacts "$ARTIFACTS_DIR" \
  fallow-results.json fallow-results-raw.json fallow-results-scoped.json \
  fallow-results.sarif fallow-stderr.log fallow-analysis-args.sh \
  fallow-changed-files.json fallow-pr.diff fallow-stale-baseline-gate-raw.json \
  fallow-stale-baseline-gate.json fallow-stale-baseline-gate-stderr.log || exit 2

RESULTS_FILE=$(artifact_path fallow-results.json)
RESULTS_RAW_FILE=$(artifact_path fallow-results-raw.json)
SCOPED_RESULTS_FILE=$(artifact_path fallow-results-scoped.json)
SARIF_FILE=$(artifact_path fallow-results.sarif)
STDERR_FILE=$(artifact_path fallow-stderr.log)
ANALYSIS_ARGS_FILE=$(artifact_path fallow-analysis-args.sh)
CHANGED_FILES_FILE=$(artifact_path fallow-changed-files.json)
PR_DIFF_ARTIFACT=$(artifact_path fallow-pr.diff)

# Keep the scope files under their artifact names. The copy happens after the
# mutation run, because the mutation run refuses a dirty worktree.
rm -f "$CHANGED_FILES_FILE" "$PR_DIFF_ARTIFACT"
if [ -n "$INPUT_CHANGED_SINCE" ] && [ -n "${FALLOW_CHANGED_FILES_FILE:-}" ] && \
   [ -s "$FALLOW_CHANGED_FILES_FILE" ]; then
  cp "$FALLOW_CHANGED_FILES_FILE" "$CHANGED_FILES_FILE"
fi
if [ "${FALLOW_DIFF_FILE:-}" = "$SCOPE_DIFF_FILE" ]; then
  cp "$SCOPE_DIFF_FILE" "$PR_DIFF_ARTIFACT"
fi

if [ -n "${GITHUB_ENV:-}" ]; then
  printf '%s\n' \
    "FALLOW_RESULTS_FILE=${RESULTS_FILE}" \
    "FALLOW_SCOPED_RESULTS_FILE=${SCOPED_RESULTS_FILE}" \
    "FALLOW_ANALYSIS_ARGS_FILE=${ANALYSIS_ARGS_FILE}" \
    "FALLOW_CHANGED_FILES_FILE=${CHANGED_FILES_FILE}" \
    "FALLOW_SARIF_FILE=${SARIF_FILE}" >> "$GITHUB_ENV"
fi
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  printf '%s\n' \
    "changed_files_unavailable=${FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE:-false}" \
    "changed_since=${INPUT_CHANGED_SINCE}" >> "$GITHUB_OUTPUT"
fi

# --- Check for --sarif-file support ---

HAS_SARIF_FILE=false
if { [ "$INPUT_COMMAND" = "dead-code" ] || [ "$INPUT_COMMAND" = "check" ] || [ "$INPUT_COMMAND" = "architecture" ] || [ -z "$INPUT_COMMAND" ]; }; then
  HELP_TMP=$(mktemp)
  HELP_ERR=$(mktemp)
  fallow dead-code --help > "$HELP_TMP" 2> "$HELP_ERR" || true
  replay_stderr_as_debug "$HELP_ERR" "fallow dead-code --help"
  if /usr/bin/grep -q -- '--sarif-file' "$HELP_TMP"; then
    HAS_SARIF_FILE=true
  fi
  rm -f "$HELP_TMP"
fi

# --- Check for --no-type-aware support ---
# Only probed for the explicit `type-aware: false` opt-out; the flag is global
# on supporting CLIs, so any subcommand help lists it.

HAS_NO_TYPE_AWARE=false
if [ "${INPUT_TYPE_AWARE:-}" = "false" ]; then
  TYPE_AWARE_PROBE_ERR=$(mktemp)
  if fallow dead-code --help 2> "$TYPE_AWARE_PROBE_ERR" | /usr/bin/grep -q -- '--no-type-aware'; then
    HAS_NO_TYPE_AWARE=true
  fi
  replay_stderr_as_debug "$TYPE_AWARE_PROBE_ERR" "fallow dead-code --help"
fi

# --- Build and run main analysis ---

ARGS=()
build_common_args json
build_command_args true

EXTRA_ARGS=()
if [ -n "${INPUT_ARGS:-}" ]; then
  read -ra EXTRA_ARGS <<< "$INPUT_ARGS"
fi

# Path prefixes affect only repository-facing presentation formats. Pull them
# out of the analysis invocation (whose primary format is JSON) and propagate
# the explicit override to later composite-action steps via GITHUB_ENV.
FALLOW_RENDER_PATH_PREFIX_SET=0
FALLOW_RENDER_PATH_PREFIX=""
FILTERED_EXTRA_ARGS=()
for ((i = 0; i < ${#EXTRA_ARGS[@]}; i++)); do
  arg="${EXTRA_ARGS[$i]}"
  case "$arg" in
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
if [ -n "${GITHUB_ENV:-}" ]; then
  # Preserve exact argv for pinned-CLI compatibility as inert runner-owned
  # data. Later steps parse this JSON instead of executing a workspace file.
  ANALYSIS_ARGS_JSON=$(jq -cn --args '$ARGS.positional' -- "${ARGS[@]}" "${EXTRA_ARGS[@]}")
  printf '%s\n' \
    "FALLOW_RENDER_PATH_PREFIX_SET=${FALLOW_RENDER_PATH_PREFIX_SET}" \
    "FALLOW_RENDER_PATH_PREFIX=${FALLOW_RENDER_PATH_PREFIX}" \
    "FALLOW_ANALYSIS_ARGS_JSON=${ANALYSIS_ARGS_JSON}" >> "$GITHUB_ENV"
fi

# Run analysis — no --fail-on-issues so subsequent steps always run.
# Bare invocations may emit an error JSON (e.g., health on a non-git repo)
# followed by the actual combined results. Use jq -s 'last' to extract only
# the final JSON object so downstream parsing sees a single valid result.
{
  printf 'FALLOW_ANALYSIS_ARGS=('
  printf '%q ' "${ARGS[@]}" "${EXTRA_ARGS[@]}"
  printf ')\n'
} > "$ANALYSIS_ARGS_FILE"

if ! fallow "${ARGS[@]}" "${EXTRA_ARGS[@]}" > "$RESULTS_RAW_FILE" 2> "$STDERR_FILE"; then
  if [ ! -s "$RESULTS_RAW_FILE" ] || ! jq -e '.' "$RESULTS_RAW_FILE" > /dev/null 2>&1; then
    echo "::error::Fallow failed to run"
    replay_without_commands "$STDERR_FILE" "$RESULTS_RAW_FILE"
    exit 2
  fi
fi
jq -s 'last' "$RESULTS_RAW_FILE" > "$RESULTS_FILE"
rm -f "$RESULTS_RAW_FILE"
if jq -e '.error == true' "$RESULTS_FILE" > /dev/null 2>&1; then
  MESSAGE=$(jq -r '.message // "Fallow failed"' "$RESULTS_FILE")
  EXIT_CODE=$(jq -r '.exit_code // 2' "$RESULTS_FILE")
  echo "::error::$(escape_command_data "$MESSAGE")"
  exit "$EXIT_CODE"
fi

# --- Baseline staleness and the opt-in stale-baseline gate ---------------
# The CLI reports both on stderr only, which `--quiet` removes and which this
# script would replay as `::debug::`, so 3.26.0's warning and gate never reached
# an action user (issue #2673). Read them from the envelope instead: it carries
# `baseline_staleness` whenever a baseline was loaded, and `gate_trips` is the
# same boolean `--fail-on-stale-baseline` exits on, so the rule stays in Rust.
#
# Reading the advisory is independent of the gate. A pull-request run is scoped
# and a scoped run cannot judge a whole-project baseline, so the unscoped
# re-read below happens for any run that loaded one; the gate input only decides
# whether a stale baseline fails the job.
#
# Every branch that cannot read an answer fails OPEN. A pinned older binary, or
# a command that reports no staleness, produces a warning and a green run: a
# gate that fires because it could not read its input is worse than no gate.
# Combinations that cannot work at all are rejected earlier, at input
# validation, with exit 2.

STALE_BASELINE_GATE_FAILED=false
BASELINE_STALENESS_JQ='.baseline_staleness // .summary.baseline_staleness // .check.baseline_staleness // empty'

# Read one member of the staleness object from an envelope file. Prints nothing
# when the object or the member is absent.
#
# `section` selects which staleness object to read: empty for the single-analysis
# commands, whose object the `//` chain finds, or one section prefix for `audit`,
# which carries up to three and whose first-match chain would report one of them
# under every label.
read_staleness_field() {
  local file=$1 field=$2 section=${3:-}
  local selector="${BASELINE_STALENESS_JQ}"
  if [ -n "$section" ]; then
    selector="${section}.baseline_staleness // empty"
  fi
  # `// empty` cannot be used here: jq treats `false` as absent, which would
  # silently blank `change_scoped: false` and `gate_trips: false`.
  jq_debug -r --arg field "$field" \
    "(${selector}) | if has(\$field) then .[\$field] else empty end" \
    "$file" || true
}

# `scope_reasons` needs its own reader: it is an array, and the scalar reader
# above returns the raw jq rendering of one, which is not a log line.
read_staleness_scope_reasons() {
  local file=$1 section=${2:-} selector="${BASELINE_STALENESS_JQ}"
  if [ -n "$section" ]; then
    selector="${section}.baseline_staleness // empty"
  fi
  jq_debug -r "(${selector}) | (.scope_reasons // []) | join(\", \")" \
    "$file" || true
}

# `saved_by` names the command that wrote a baseline another command saved. The
# value set is open, so any kebab-case token passes. Any other value reads as
# absent, so a log line never quotes unexpected text. The jq selector keeps
# only a string, so a literal null (or a number) is absent here and never the
# text "null".
read_staleness_saved_by() {
  local file=$1 section=${2:-} selector="${BASELINE_STALENESS_JQ}" value
  if [ -n "$section" ]; then
    selector="${section}.baseline_staleness // empty"
  fi
  value=$(jq_debug -r "(${selector}) | .saved_by? | strings" "$file" || true)
  case "$value" in
    ""|*[!a-z-]*) ;;
    *) printf '%s' "$value" ;;
  esac
}

read_all_staleness_fields() {
  local file=$1
  BASELINE_ENTRIES=$(read_staleness_field "$file" baseline_entries)
  BASELINE_MATCHED=$(read_staleness_field "$file" matched_entries)
  BASELINE_STALE_ENTRIES=$(read_staleness_field "$file" stale_entries)
  BASELINE_TIGHTENABLE_ENTRIES=$(read_staleness_field "$file" tightenable_entries)
  BASELINE_ADVISORY=$(read_staleness_field "$file" warning)
  BASELINE_GATE_TRIPS=$(read_staleness_field "$file" gate_trips)
  BASELINE_CHANGE_SCOPED=$(read_staleness_field "$file" change_scoped)
  BASELINE_UNRECOGNISED=$(read_staleness_field "$file" unrecognised_format)
  BASELINE_SAVED_BY=$(read_staleness_saved_by "$file")
  BASELINE_SCOPE_REASONS=$(read_staleness_scope_reasons "$file")
}

read_all_staleness_fields "$RESULTS_FILE"

# True when every channel that narrowed the run is one this script added, so
# removing them can produce a run that CAN judge the baseline. Production mode
# and workspace scoping are the user's own choice about what to analyze, are
# never removed, and make the re-read pointless. The binary reports production
# only when the run and the file differ, so a production run stays eligible when
# the file was saved in production mode. The re-read keeps --production.
#
# Driven by the run's own scope_reasons when the binary reports them, so
# scoping smuggled through the 'args' input is visible here instead of sending
# the script into a re-read that comes back narrowed anyway. A binary that
# predates the member falls back to the input-based guess, which is the only
# reading available there.
BASELINE_REMOVABLE_SCOPE_REASONS="diff changed-since package-baselines changed-files scope file issue-type-filter"

# An argument replaces the `baseline` input's reasons, for a bare-run section
# baseline that carries its own staleness object.
action_can_rerun_unscoped() {
  local reasons="${BASELINE_SCOPE_REASONS:-}"
  if [ $# -gt 0 ]; then
    reasons=$1
  fi
  if [ -n "$reasons" ]; then
    local reason
    for reason in $(printf '%s' "$reasons" | tr ',' ' '); do
      case " ${BASELINE_REMOVABLE_SCOPE_REASONS} " in
        *" ${reason} "*) ;;
        *) return 1 ;;
      esac
    done
    return 0
  fi
  if [ "${INPUT_PRODUCTION:-}" = "true" ]; then return 1; fi
  if [ "${INPUT_PRODUCTION_DEAD_CODE:-}" = "true" ]; then return 1; fi
  if [ "${INPUT_PRODUCTION_HEALTH:-}" = "true" ]; then return 1; fi
  if [ "${INPUT_PRODUCTION_DUPES:-}" = "true" ]; then return 1; fi
  if [ -n "${INPUT_WORKSPACE:-}" ]; then return 1; fi
  if [ -n "${INPUT_CHANGED_WORKSPACES:-}" ]; then return 1; fi
  return 0
}

# The channels that narrowed the run, as a parenthetical for a log line. Empty
# when the binary does not report them.
baseline_scope_clause() {
  if [ -n "${BASELINE_SCOPE_REASONS:-}" ]; then
    printf ' (%s)' "$BASELINE_SCOPE_REASONS"
  fi
}

# Why a narrowed run cannot be re-read unscoped. Falls back to the two inputs
# the guess is built from, for a binary that reports no scope_reasons.
baseline_unremovable_scope_clause() {
  if [ -n "${BASELINE_SCOPE_REASONS:-}" ]; then
    printf ' (%s)' "$BASELINE_SCOPE_REASONS"
  else
    printf ' (production mode or workspace scoping)'
  fi
}

# Build the re-read's argv as an element-wise copy of the analysis argv with
# every narrowing flag and every workspace-writing flag removed. Never rebuilt
# from $INPUT_ARGS: re-splitting user input would reintroduce word splitting.
build_stale_gate_args() {
  GATE_ARGS=()
  local skip_next=false skip_next_if_value=false arg
  for arg in "${ARGS[@]}" "${EXTRA_ARGS[@]}"; do
    if [ "$skip_next" = "true" ]; then
      skip_next=false
      continue
    fi
    # `--save-snapshot` takes an optional value, so its argument is only the
    # next element when that element is not itself a flag. Skipping
    # unconditionally would eat whatever followed the bare form.
    if [ "$skip_next_if_value" = "true" ]; then
      skip_next_if_value=false
      case "$arg" in
        --*) ;;
        *) continue ;;
      esac
    fi
    case "$arg" in
      # Narrowing channels the action added.
      --changed-since|--scope|--file)
        skip_next=true
        continue
        ;;
      --changed-since=*|--scope=*|--file=*)
        continue
        ;;
      # Writing flags: a re-read must not rewrite a baseline, a regression
      # baseline, the uploaded SARIF, or apply fixes.
      --save-baseline|--save-regression-baseline|--sarif-file)
        skip_next=true
        continue
        ;;
      --save-baseline=*|--save-regression-baseline=*|--sarif-file=*|--save-snapshot=*)
        continue
        ;;
      --save-snapshot)
        skip_next_if_value=true
        continue
        ;;
      # `--min-score` is a section selector, so a score-only envelope may carry
      # no `baseline_staleness` and the #2674 gate would go silent with no
      # message at all. Stripping is free: this run's status is discarded and
      # only the staleness object is read from it. `--complexity` rides along
      # because the action only added it to keep that envelope populated.
      --min-score)
        skip_next=true
        continue
        ;;
      --min-score=*|--complexity)
        continue
        ;;
      --fail-on-regression|--yes)
        continue
        ;;
    esac
    local dropped=false flag
    for flag in ${ISSUE_TYPE_FLAGS[@]+"${ISSUE_TYPE_FLAGS[@]}"}; do
      if [ "$arg" = "$flag" ]; then
        dropped=true
        break
      fi
    done
    if [ "$dropped" = "true" ]; then
      continue
    fi
    GATE_ARGS+=("$arg")
  done
  # The package map comes from the config, so dropping flags does not remove
  # it; the re-read turns it off. Only a binary that reports the reason
  # receives the flag, so an older binary never sees it.
  case ", ${BASELINE_SCOPE_REASONS:-}, " in
    *", package-baselines, "*) GATE_ARGS+=("--no-package-baselines") ;;
  esac
}

# Re-read the baseline over the whole project so the advisory and the gate have
# something they can judge. Report-discarding: its envelope feeds nothing but
# the staleness read.
run_stale_gate_analysis() {
  build_stale_gate_args
  local started ended
  started=$SECONDS
  echo "fallow: re-reading the baseline over the whole project, which a scoped run cannot judge" >&2
  # This run exits 1 on findings, which is not an error here, so its status is
  # discarded and the file is validated instead. FALLOW_DIFF_FILE is cleared
  # because diff scoping reaches the CLI through the environment, not argv.
  env -u FALLOW_DIFF_FILE fallow "${GATE_ARGS[@]}" \
    > "$GATE_RESULTS_RAW_FILE" 2> "$GATE_STDERR_FILE" || true
  ended=$SECONDS
  echo "fallow: unscoped baseline re-read finished in $((ended - started))s" >&2
  if [ -s "$GATE_STDERR_FILE" ]; then
    while IFS= read -r line; do
      echo "::debug::baseline re-read: $(escape_command_data "$line")"
    done < "$GATE_STDERR_FILE"
  fi
  if [ ! -s "$GATE_RESULTS_RAW_FILE" ] || ! jq -e '.' "$GATE_RESULTS_RAW_FILE" > /dev/null 2>&1; then
    return 1
  fi
  jq_debug -s 'last' "$GATE_RESULTS_RAW_FILE" > "$GATE_RESULTS_FILE" || return 1
  if jq -e '.error == true' "$GATE_RESULTS_FILE" > /dev/null 2>&1; then
    return 1
  fi
  return 0
}

# Name the gate only when it was asked for, so a run that wanted no gate does
# not read as if one failed.
# A run that asked for the gate and did not get one has a problem worth a
# warning. A run that asked for nothing does not: production mode plus a
# baseline is an ordinary configuration, and warning on every pull request about
# a judgement nobody requested is noise the repository cannot turn off. The CLI
# itself is silent there, so the notice level matches it.
STALE_GATE_STOOD_DOWN=false
stale_baseline_stand_down() {
  local reason=$1 remedy=$2
  STALE_GATE_STOOD_DOWN=true
  if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ]; then
    echo "::warning::fallow: baseline staleness could not be judged on this run because ${reason}. fail-on-stale-baseline stood down. ${remedy}"
  else
    echo "::notice::fallow: baseline staleness could not be judged on this run because ${reason}. ${remedy}"
  fi
}

# --- Bare-run section baselines ---
#
# The bare run reads `baseline` as the dead-code baseline, and the
# `health-baseline` and `dupes-baseline` inputs through their own flags. The
# `//` chain above reads the dead-code object only, and the step outputs stay
# bound to the `baseline` input. These two baselines get their own lines and
# arm the same gate. Each row is label:jq-section:command:input-variable.
BARE_SECTION_ROWS=(
  'health:.health.summary:health:RESOLVED_HEALTH_BASELINE'
  'dupes:.dupes:dupes:RESOLVED_DUPES_BASELINE'
)
BARE_SECTION_GATE_FAILURES=()

# True when a bare-run section baseline covers only part of the project and
# every channel that narrowed it is one the unscoped re-read removes. The
# envelope tells which baselines the run loaded, from an input, a flag in
# `args` or the config.
bare_sections_need_rerun() {
  local file=$1 row section
  [ -z "${INPUT_COMMAND:-}" ] || return 1
  for row in "${BARE_SECTION_ROWS[@]}"; do
    section=$(printf '%s' "$row" | cut -d: -f2)
    [ "$(read_staleness_field "$file" change_scoped "$section")" = "true" ] || continue
    if action_can_rerun_unscoped "$(read_staleness_scope_reasons "$file" "$section")"; then
      return 0
    fi
  done
  return 1
}

# The bare-run input that reads a baseline the named command saved.
bare_input_for_writer() {
  case "$1" in
    dead-code) printf 'baseline' ;;
    dupes) printf 'dupes-baseline' ;;
    health) printf 'health-baseline' ;;
  esac
}

# Report each bare-run section baseline the way the block below reports the
# `baseline` input, and collect a gate failure for each one that trips.
bare_section_baseline_report() {
  local file=$1 row label section command input path entries stale
  local advisory trips scoped reasons unrecognised saved_by home resave where
  [ -z "${INPUT_COMMAND:-}" ] || return 0
  for row in "${BARE_SECTION_ROWS[@]}"; do
    label=${row%%:*}
    section=$(printf '%s' "$row" | cut -d: -f2)
    command=$(printf '%s' "$row" | cut -d: -f3)
    input=${row##*:}
    path=${!input:-}
    entries=$(read_staleness_field "$file" baseline_entries "$section")
    if [ -n "$path" ]; then
      where="at ${path}"
      resave="Re-save it with \`fallow ${command} --save-baseline ${path}\`."
    elif bare_section_flag_in_args "$label"; then
      where="passed through args"
      resave="Re-save it with \`fallow ${command} --save-baseline\`."
    elif [ -n "$entries" ]; then
      where="that this run loaded"
      resave="Re-save it with \`fallow ${command} --save-baseline\`."
    else
      continue
    fi
    if [ -z "$entries" ]; then
      if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ]; then
        stale_baseline_stand_down "it reported no staleness for the ${label} baseline" "A fallow that predates this feature cannot report it: pin a current version."
      fi
      continue
    fi
    trips=$(read_staleness_field "$file" gate_trips "$section")
    unrecognised=$(read_staleness_field "$file" unrecognised_format "$section")
    if [ "$unrecognised" = "true" ]; then
      saved_by=$(read_staleness_saved_by "$file" "$section")
      home=$(bare_input_for_writer "$saved_by")
      if [ -n "$saved_by" ] && [ -n "$home" ]; then
        echo "::warning::fallow: \`fallow ${saved_by}\` saved the ${label} baseline ${where}, so this run reads nothing from it and it suppresses nothing. Pass that file with the ${home} input instead."
      else
        echo "::warning::fallow: the ${label} baseline ${where} has no entries this run recognises. It may be a baseline saved by another command, or an empty file. Either way it suppresses nothing."
      fi
      if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ] && [ "$trips" = "true" ]; then
        BARE_SECTION_GATE_FAILURES+=("Fallow baseline gate failed: the ${label} baseline ${where} suppresses nothing, because this run cannot read it as a \`fallow ${command}\` baseline. Point the ${label}-baseline input at a \`fallow ${command} --save-baseline\` file, or set fail-on-stale-baseline: false.")
      fi
      continue
    fi
    scoped=$(read_staleness_field "$file" change_scoped "$section")
    if [ "$scoped" = "true" ]; then
      reasons=$(read_staleness_scope_reasons "$file" "$section")
      stale_baseline_stand_down "the ${label} analysis covered only part of the project${reasons:+ (${reasons})}" "Run an unscoped job to judge the ${label} baseline."
      continue
    fi
    stale=$(read_staleness_field "$file" stale_entries "$section")
    tightenable=$(read_staleness_field "$file" tightenable_entries "$section")
    tightenable=${tightenable:-0}
    advisory=$(read_staleness_field "$file" warning "$section")
    case "$advisory" in
      partial)
        echo "::warning::fallow: the ${label} baseline ${where} is partially stale: ${stale} of ${entries} entries matched nothing this run, so it protects less than what was saved. ${resave}"
        ;;
      zero-overlap)
        echo "::warning::fallow: the ${label} baseline ${where} has ${entries} entries but matched nothing this run. Paths may have changed, or the baseline was saved elsewhere. ${resave}"
        ;;
      *)
        if [ "$trips" = "true" ]; then
          if [ "${stale:-0}" = "0" ] && [ "$tightenable" -gt 0 ] 2> /dev/null; then
            echo "::warning::fallow: ${tightenable} of ${entries} entries in the ${label} baseline ${where} can be tightened to a lower severity. Run \`fallow baselines prune\`. ${resave}"
          elif [ "$tightenable" -gt 0 ] 2> /dev/null; then
            echo "::warning::fallow: ${stale} of ${entries} entries in the ${label} baseline ${where} matched nothing this run, and ${tightenable} can be tightened to a lower severity. Run \`fallow baselines prune\`. ${resave}"
          else
            echo "::warning::fallow: ${stale} of ${entries} entries in the ${label} baseline ${where} matched nothing this run. The project may be clean, or the baseline may no longer describe it. ${resave}"
          fi
        fi
        ;;
    esac
    if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ] && [ "$trips" = "true" ]; then
      if [ "${stale:-0}" = "0" ] && [ "$tightenable" -gt 0 ] 2> /dev/null; then
        BARE_SECTION_GATE_FAILURES+=("Fallow baseline gate failed: ${tightenable} of ${entries} entries in the ${label} baseline ${where} can be tightened to a lower severity. Run \`fallow baselines prune\`, or set fail-on-stale-baseline: false.")
      elif [ "$tightenable" -gt 0 ] 2> /dev/null; then
        BARE_SECTION_GATE_FAILURES+=("Fallow baseline gate failed: ${stale} of ${entries} entries in the ${label} baseline ${where} matched nothing this run, and ${tightenable} can be tightened to a lower severity. Run \`fallow baselines prune\`, or set fail-on-stale-baseline: false.")
      else
        BARE_SECTION_GATE_FAILURES+=("Fallow baseline gate failed: ${stale} of ${entries} entries in the ${label} baseline ${where} matched nothing this run. Re-save it with \`fallow ${command} --save-baseline\`, or set fail-on-stale-baseline: false.")
      fi
    fi
  done
}

STALE_REREAD=false
if [ -n "${RESOLVED_BASELINE:-}" ] && [ -z "$BASELINE_ENTRIES" ]; then
  if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ]; then
    stale_baseline_stand_down "it reported no baseline staleness" "A fallow that predates this feature cannot report it: pin a current version, or run the gate on dead-code, dupes or health."
  fi
elif [ "$BASELINE_CHANGE_SCOPED" = "true" ]; then
  if action_can_rerun_unscoped; then
    STALE_REREAD=true
  else
    stale_baseline_stand_down "it analyzed only part of the project$(baseline_unremovable_scope_clause)" "Run an unscoped job to judge the baseline."
  fi
fi

# The bare run also reads `health-baseline` and `dupes-baseline`. Each one has
# its own staleness object in its own section of the envelope, so a run that
# loads only those still needs the unscoped re-read on a pull request.
if [ "${STALE_REREAD:-false}" = "false" ] && bare_sections_need_rerun "$RESULTS_FILE"; then
  STALE_REREAD=true
fi

SECTION_STALENESS_FILE="$RESULTS_FILE"
if [ "${STALE_REREAD:-false}" = "true" ]; then
  GATE_RESULTS_RAW_FILE="${ARTIFACTS_DIR}/fallow-stale-baseline-gate-raw.json"
  GATE_RESULTS_FILE="${ARTIFACTS_DIR}/fallow-stale-baseline-gate.json"
  GATE_STDERR_FILE="${ARTIFACTS_DIR}/fallow-stale-baseline-gate-stderr.log"
  if run_stale_gate_analysis; then
    read_all_staleness_fields "$GATE_RESULTS_FILE"
    if [ "$BASELINE_CHANGE_SCOPED" = "true" ]; then
      stale_baseline_stand_down "the unscoped re-read was still narrowed to part of the project$(baseline_scope_clause)" "Remove the positional path from the 'args' input to judge the baseline."
    fi
    SECTION_STALENESS_FILE="$GATE_RESULTS_FILE"
  else
    stale_baseline_stand_down "the unscoped baseline re-read produced no readable result" "The primary analysis is unaffected; the step debug log carries its stderr."
    # The line above covers every baseline of the run, so the sections add none.
    SECTION_STALENESS_FILE=""
  fi
fi

if [ -n "$SECTION_STALENESS_FILE" ]; then
  bare_section_baseline_report "$SECTION_STALENESS_FILE"
fi

# The checks before the run count a config baseline that the run may still not
# load. The envelope tells whether it did, so a gate with nothing to judge says
# so here instead of a silent pass.
if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ] && [ "$STALE_GATE_STOOD_DOWN" = "false" ] \
    && [ -z "$BASELINE_ENTRIES" ] && [ -n "$SECTION_STALENESS_FILE" ] \
    && ! jq -e '[.health.summary.baseline_staleness?, .dupes.baseline_staleness?] | any(. != null)' \
      "$SECTION_STALENESS_FILE" > /dev/null 2>&1; then
  stale_baseline_stand_down "the run loaded no baseline" "Check the baseline inputs and the 'baselines' section of the config."
fi
if [ "${STALE_REREAD:-false}" = "true" ]; then
  rm -f "$GATE_RESULTS_RAW_FILE" "$GATE_RESULTS_FILE" "$GATE_STDERR_FILE"
fi

# `fallow audit` loads up to three baselines and judges none of them: every
# audit narrows to the files that changed against its base, so a whole-project
# baseline matches less of the run for reasons that are not rot. It says so once
# on stderr, which `--quiet` removes and this script replays as `::debug::`, so
# an audit user never learned that the baseline they pass is inert (issue
# #2677).
#
# Read each section separately rather than lengthening the single-analysis `//`
# chain: that chain is first-match, so an audit with three baselines would
# report one of them and hide the other two. One notice per object found, and
# the single-analysis step outputs stay bound to their own read, because
# overloading them would make `baseline-stale-entries` mean a different baseline
# from one run to the next.
#
# A notice, not a warning: nobody asked for a judgement here, and the CLI itself
# is silent unless the gate flag was passed. The unreachable-combination check
# at input validation already rejects `command: audit` with the gate.
audit_baseline_notices() {
  local file=$1 row label command input section entries unrecognised saved_by path
  # label:jq-prefix:command:input-variable. The label names the envelope
  # section a reader goes looking in; the command is what they have to run, and
  # the two differ:
  # `duplication` is served by `fallow dupes` and `complexity` by
  # `fallow health`.
  for row in \
    'dead-code:.dead_code:dead-code:INPUT_DEAD_CODE_BASELINE' \
    'duplication:.duplication:dupes:INPUT_DUPES_BASELINE' \
    'complexity:.complexity.summary:health:INPUT_HEALTH_BASELINE'
  do
    label=${row%%:*}
    section=$(printf '%s' "$row" | cut -d: -f2)
    command=$(printf '%s' "$row" | cut -d: -f3)
    input=${row##*:}
    # Through the shared reader, so this loop reads a member the same way the
    # single-analysis path does. The reader guards with `has`, which keeps a
    # literal `false` distinct from an absent member. The inline `// empty` it
    # replaces collapsed the two. No consumer here saw a difference, because each
    # one compares the value against the string `true`.
    entries=$(read_staleness_field "$file" baseline_entries "$section")
    # Absent means that baseline was never loaded, which is not worth a line.
    if [ -z "$entries" ]; then
      continue
    fi
    unrecognised=$(read_staleness_field "$file" unrecognised_format "$section")
    saved_by=$(read_staleness_saved_by "$file" "$section")
    # Audit resolves all three from project config as well as from inputs, so
    # there is not always a path to echo back.
    path=$(eval "printf '%s' \"\${${input}:-}\"")
    if [ "$unrecognised" = "true" ] && [ -n "$saved_by" ]; then
      if [ -n "$path" ]; then
        echo "::warning::fallow: \`fallow ${saved_by}\` saved the ${label} baseline at ${path}, so this command reads nothing from it and it suppresses nothing."
      else
        echo "::warning::fallow: \`fallow ${saved_by}\` saved the ${label} baseline, so this command reads nothing from it and it suppresses nothing."
      fi
      continue
    fi
    if [ "$unrecognised" = "true" ]; then
      if [ -n "$path" ]; then
        echo "::warning::fallow: the ${label} baseline at ${path} has no entries this command recognises. It may be a baseline saved by another command, or an empty file. Either way it suppresses nothing."
      else
        echo "::warning::fallow: the ${label} baseline has no entries this command recognises. It may be a baseline saved by another command, or an empty file. Either way it suppresses nothing."
      fi
      continue
    fi
    if [ -n "$path" ]; then
      echo "::notice::fallow: the ${label} baseline (${path}) has ${entries} entries and was not judged on this run: fallow audit analyzes only the files that changed against its base. Run 'fallow ${command} --baseline ${path}' over the whole project to check it."
    else
      echo "::notice::fallow: the ${label} baseline has ${entries} entries and was not judged on this run: fallow audit analyzes only the files that changed against its base. Run 'fallow ${command}' with that baseline over the whole project to check it."
    fi
  done
}

if [ "$INPUT_COMMAND" = "audit" ]; then
  audit_baseline_notices "$RESULTS_FILE"
fi

# A baseline written by another command suppresses nothing, so the counts below
# are all zero and read exactly like a baseline saved on a project that had
# nothing to record. A repository that pointed `baseline` at the wrong file
# would otherwise gate on it forever. Distinct from the `-z` branch above, which
# means the run reported no staleness at all.
#
# Ahead of the advisory rather than beside it: the binary now trips the gate on
# such a file, so the `*)` arm below would add "0 of 0 baseline entries matched
# nothing this run" next to the line that says what is actually wrong.
#
# Keyed on the binary's own verdict rather than on a zero entry count, which a
# baseline saved on a green main with nothing to record carries too: warning on
# every run about a correctly saved baseline is noise the repository cannot turn
# off. Not gated on the `baseline` input either, so a baseline passed through
# `args` earns the same line; the path is named only when this script knows it.
#
# The advisory and the gate answer different questions and legitimately
# disagree, so warn on either. A rotted baseline on a project with nothing left
# to report is `warning: none` with `gate_trips: true`, and that is exactly the
# case issue #2673 was filed about.
if [ "${BASELINE_UNRECOGNISED:-}" = "true" ] && [ -n "${BASELINE_SAVED_BY:-}" ]; then
  if [ -n "${RESOLVED_BASELINE:-}" ]; then
    echo "::warning::fallow: \`fallow ${BASELINE_SAVED_BY}\` saved the baseline at ${RESOLVED_BASELINE}, so this command reads nothing from it and it suppresses nothing."
  else
    echo "::warning::fallow: \`fallow ${BASELINE_SAVED_BY}\` saved the loaded baseline, so this command reads nothing from it and it suppresses nothing."
  fi
elif [ "${BASELINE_UNRECOGNISED:-}" = "true" ]; then
  if [ -n "${RESOLVED_BASELINE:-}" ]; then
    echo "::warning::fallow: the baseline at ${RESOLVED_BASELINE} has no entries this command recognises. It may be a baseline saved by another command, or an empty file. Either way it suppresses nothing."
  else
    echo "::warning::fallow: the loaded baseline has no entries this command recognises. It may be a baseline saved by another command, or an empty file. Either way it suppresses nothing."
  fi
elif [ -n "$BASELINE_ENTRIES" ]; then
  case "$BASELINE_ADVISORY" in
    partial)
      echo "::warning::fallow: baseline is partially stale: ${BASELINE_STALE_ENTRIES} of ${BASELINE_ENTRIES} entries matched nothing this run, so it protects less than what was saved. Re-save it with the save-baseline input."
      ;;
    zero-overlap)
      echo "::warning::fallow: baseline has ${BASELINE_ENTRIES} entries but matched nothing this run. Paths may have changed, or the baseline was saved elsewhere. Re-save it with the save-baseline input."
      ;;
    *)
      if [ "$BASELINE_GATE_TRIPS" = "true" ]; then
        if [ "${BASELINE_STALE_ENTRIES:-0}" = "0" ] && [ "${BASELINE_TIGHTENABLE_ENTRIES:-0}" -gt 0 ] 2> /dev/null; then
          echo "::warning::fallow: ${BASELINE_TIGHTENABLE_ENTRIES} of ${BASELINE_ENTRIES} baseline entries can be tightened to a lower severity. Run \`fallow baselines prune\`, or re-save it with the save-baseline input."
        elif [ "${BASELINE_TIGHTENABLE_ENTRIES:-0}" -gt 0 ] 2> /dev/null; then
          echo "::warning::fallow: ${BASELINE_STALE_ENTRIES} of ${BASELINE_ENTRIES} baseline entries matched nothing this run, and ${BASELINE_TIGHTENABLE_ENTRIES} can be tightened to a lower severity. Run \`fallow baselines prune\`, or re-save it with the save-baseline input."
        else
          echo "::warning::fallow: ${BASELINE_STALE_ENTRIES} of ${BASELINE_ENTRIES} baseline entries matched nothing this run. The project may be clean, or the baseline may no longer describe it. Re-save it with the save-baseline input."
        fi
      fi
      ;;
  esac
fi

if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = "true" ] && [ "$BASELINE_GATE_TRIPS" = "true" ]; then
  STALE_BASELINE_GATE_FAILED=true
fi
if [ ${#BARE_SECTION_GATE_FAILURES[@]} -gt 0 ]; then
  STALE_BASELINE_GATE_FAILED=true
fi

# A findings exit code can still carry a valid JSON envelope, so the analysis
# command above cannot rely on its exit status alone. Record the effective
# semantic completeness gate now, then fail only after artifacts and outputs
# have been published for downstream action steps.
TYPE_AWARE_COMPLETENESS_FAILED=false
if ! jq -e --arg requested "${INPUT_TYPE_AWARE_REQUIRE:-}" '
    (
      ._meta.type_aware
      // ._meta.check.type_aware
      // ._meta.health.type_aware
      // .check._meta.type_aware
      // .dead_code._meta.type_aware
      // null
    ) as $type_aware
    | (($type_aware.required_completeness // $requested) != "complete")
      or (
        ($type_aware != null)
        and
        ($type_aware.identity.completeness == "complete")
        and ([ $type_aware.queries[]? | select(.status != "complete") ] | length == 0)
      )
  ' "$RESULTS_FILE" > /dev/null 2>&1; then
  TYPE_AWARE_COMPLETENESS_FAILED=true
fi

# --- Gate verdicts (issues #2680, #2681, #2683, #2685) ---
#
# Every gate the run armed publishes `status` and `enforced` in
# `gate_outcomes` at the envelope root, computed by the same Rust rule that
# decides the exit code. The action reads that instead of the process status,
# which it deliberately discards whenever stdout parses as JSON.
#
# A gate fails the job only when all three hold: the input that owns it asked
# for it, its status is `fail`, and the CLI marked it `enforced`. The first
# condition is what keeps `fail-on-issues: false` authoritative: a flag that
# arrived through `args:` produces a warning, never a failure. One exception is
# deliberate: `parse-error` has no input, and its entry exists only when
# `failOnParseError` or `--fail-on-parse-error` armed it, so a flag in `args:`
# does fail the job there (see `gate_input_value`).
GATE_FAILURES=()
GATE_FAILED_NAMES=()
GATE_WARNED_NAMES=()
GATE_SKIPPED_NAMES=()
GATE_PASSED_NAMES=()
SECURITY_GATE_FAILED=false

HAS_GATE_OUTCOMES=false
if jq -e 'has("gate_outcomes")' "$RESULTS_FILE" > /dev/null 2>&1; then
  HAS_GATE_OUTCOMES=true
fi

# A gate name reaches both `$GITHUB_OUTPUT` and a workflow command, so anything
# that is not a plain kebab-case identifier is dropped rather than echoed.
gate_name_is_safe() {
  case "$1" in
    *[!a-z0-9-]*) return 1 ;;
    "") return 1 ;;
    *) return 0 ;;
  esac
}

# `has()` rather than `// empty`: jq treats a `false` value as absent under the
# alternative operator, which would blank every `enforced: false`.
read_gate_member() {
  jq_debug -r --arg gate "$1" --arg member "$2" '
    (.gate_outcomes // {}) as $gates
    | if ($gates | has($gate)) and ($gates[$gate] | has($member))
      then ($gates[$gate][$member] | tostring)
      else "" end
  ' "$RESULTS_FILE" || true
}

# Which input owns which gate. A gate with no owning input set is reported and
# never fails the job.
gate_input_value() {
  case "$1" in
    regression)            printf '%s' "${INPUT_FAIL_ON_REGRESSION:-}" ;;
    duplication-threshold) printf '%s' "${INPUT_THRESHOLD:-}" ;;
    health-min-severity)   printf '%s' "${INPUT_MIN_SEVERITY:-}" ;;
    health-min-score)      printf '%s' "${INPUT_MIN_SCORE:-}" ;;
    security)              printf '%s' "${INPUT_SECURITY_GATE:-}" ;;
    stale-baseline)        printf '%s' "${INPUT_FAIL_ON_STALE_BASELINE:-}" ;;
    type-aware-require)    printf '%s' "${INPUT_TYPE_AWARE_REQUIRE:-}" ;;
    # No input owns this gate. The CLI publishes the entry only when
    # `failOnParseError` in config or `--fail-on-parse-error` in args armed
    # it, so an entry in the envelope is the repository's own request.
    parse-error)           printf '%s' "true" ;;
    # Same for `audit.failOnWeakening` and `--fail-on-weakening`.
    guardrail-weakening)   printf '%s' "true" ;;
    # Same for `health.failOnStaleThresholdOverride` and
    # `--fail-on-stale-threshold-override`.
    stale-threshold-override) printf '%s' "true" ;;
    # `mutation.minScore` in config also arms this gate, and then the entry
    # is enforced with no input set.
    mutation-min-score)    printf '%s' "${INPUT_MUTATION_MIN_SCORE:-${MUTATION_GATE_ENFORCED:-}}" ;;
    # `mutation.minCoverage` in config or `--min-coverage` arms this gate, and
    # the CLI publishes the entry only when a minimum applies.
    mutation-min-coverage) printf '%s' "${MUTATION_COVERAGE_GATE_ENFORCED:-}" ;;
    *)                     printf '%s' "" ;;
  esac
}

gate_is_owned() {
  local value
  value=$(gate_input_value "$1")
  # `false` and `0` are the documented off switches for the boolean inputs, so
  # a gate whose input is explicitly disabled is not owned either.
  case "$value" in
    ""|false|0) return 1 ;;
    *) return 0 ;;
  esac
}

# The envelope carries these as JSON numbers, so a whole value arrives as
# "3.0". Trim it for prose; the wire keeps the number.
trim_gate_number() {
  case "$1" in
    *.0) printf '%s' "${1%.0}" ;;
    *) printf '%s' "$1" ;;
  esac
}

gate_detail() {
  case "$1" in
    regression)
      local baseline current delta
      baseline=$(jq_debug -r '(.regression.baseline_total // .check.regression.baseline_total // "") | tostring' "$RESULTS_FILE" || true)
      current=$(jq_debug -r '(.regression.current_total // .check.regression.current_total // "") | tostring' "$RESULTS_FILE" || true)
      delta=$(jq_debug -r '(.regression.delta // .check.regression.delta // "") | tostring' "$RESULTS_FILE" || true)
      if [ -n "$delta" ]; then
        printf 'issue count rose from %s to %s (delta %s, tolerance %s)' \
          "${baseline:-?}" "${current:-?}" "$delta" "${INPUT_TOLERANCE:-0}"
      fi
      ;;
    duplication-threshold)
      local observed threshold
      observed=$(read_gate_member duplication-threshold observed)
      threshold=$(read_gate_member duplication-threshold threshold)
      [ -n "$observed" ] && printf 'duplication %s%% exceeds the %s%% threshold' "$(trim_gate_number "$observed")" "$(trim_gate_number "$threshold")"
      ;;
    health-min-score)
      local observed threshold
      observed=$(read_gate_member health-min-score observed)
      threshold=$(read_gate_member health-min-score threshold)
      [ -n "$observed" ] && printf 'health score %s is below the minimum %s' "$(trim_gate_number "$observed")" "$(trim_gate_number "$threshold")"
      ;;
    health-min-severity)
      local observed floor
      observed=$(read_gate_member health-min-severity observed)
      floor=$(read_gate_member health-min-severity threshold_label)
      [ -n "$observed" ] && printf '%s finding(s) at or above %s' "$(trim_gate_number "$observed")" "${floor:-${INPUT_MIN_SEVERITY:-the configured floor}}"
      ;;
    security)
      local new_count
      new_count=$(jq_debug -r '(.gate.new_count // "") | tostring' "$RESULTS_FILE" || true)
      [ -n "$new_count" ] && printf '%s new security candidate(s) on changed lines (gate: %s)' "$new_count" "${INPUT_SECURITY_GATE:-}"
      ;;
    stale-baseline)
      if [ "${BASELINE_STALE_ENTRIES:-0}" = "0" ] && [ "${BASELINE_TIGHTENABLE_ENTRIES:-0}" -gt 0 ] 2> /dev/null; then
        printf '%s of %s entries in %s can be tightened to a lower severity' \
          "${BASELINE_TIGHTENABLE_ENTRIES}" "${BASELINE_ENTRIES:-?}" "${RESOLVED_BASELINE:-the baseline}"
      elif [ "${BASELINE_TIGHTENABLE_ENTRIES:-0}" -gt 0 ] 2> /dev/null; then
        printf '%s of %s entries in %s matched nothing this run, and %s can be tightened to a lower severity' \
          "${BASELINE_STALE_ENTRIES:-?}" "${BASELINE_ENTRIES:-?}" "${RESOLVED_BASELINE:-the baseline}" "${BASELINE_TIGHTENABLE_ENTRIES}"
      else
        printf '%s of %s entries in %s matched nothing this run' \
          "${BASELINE_STALE_ENTRIES:-?}" "${BASELINE_ENTRIES:-?}" "${RESOLVED_BASELINE:-the baseline}"
      fi
      ;;
    type-aware-require)
      printf 'semantic analysis was unavailable or partial'
      ;;
    parse-error)
      # A fork controls file names. Escape `%`, CR and LF like `san` in
      # action/jq/annotations-*.jq, so a name cannot start a workflow command.
      local files
      files=$(jq_debug -r '
        [ (.gate_outcomes["parse-error"].files // [])[]
          | (.path | gsub("%"; "%25") | gsub("\r"; "%0D") | gsub("\n"; "%0A")) as $path
          | "\($path) (\(if .reason == "nesting-too-deep" then "nests too deep to parse" else "\(.error_count) parser error\(if .error_count == 1 then "" else "s" end), the parser \(if .panicked then "stopped" else "recovered" end)" end))" ]
        | join(", ")
      ' "$RESULTS_FILE" || true)
      [ -n "$files" ] && printf 'fallow could not parse %s' "$files"
      ;;
    guardrail-weakening)
      # Only a JSON number and a kebab-case kind list reach the log.
      local observed kinds
      observed=$(jq_debug -r '.gate_outcomes["guardrail-weakening"].observed | numbers | tostring' "$RESULTS_FILE" 2> /dev/null || true)
      kinds=$(read_gate_member guardrail-weakening threshold_label)
      case "$kinds" in *[!a-z,-]*) kinds="" ;; esac
      [ -n "$observed" ] && printf 'the change weakens %s guardrail(s) (kinds: %s)' "$(trim_gate_number "$observed")" "${kinds:-armed}"
      ;;
    stale-threshold-override)
      # Only a JSON number and a kebab-case level reach the log.
      local observed level
      observed=$(jq_debug -r '.gate_outcomes["stale-threshold-override"].observed | numbers | tostring' "$RESULTS_FILE" 2> /dev/null || true)
      level=$(read_gate_member stale-threshold-override threshold_label)
      case "$level" in *[!a-z-]*) level="" ;; esac
      [ -n "$observed" ] && printf '%s health.thresholdOverrides entr(ies) are out of date (level: %s); run `fallow health --fail-on-stale-threshold-override=%s` to list them' "$(trim_gate_number "$observed")" "${level:-armed}" "${level:-no-match}"
      ;;
  esac
  # An empty detail must not make this function return non-zero: the case
  # branches end in `&&` lists, and the caller assigns the result under
  # errexit.
  return 0
}

gate_remedy() {
  case "$1" in
    regression)            printf 'Re-save the regression baseline, raise tolerance, or set fail-on-regression: false.' ;;
    duplication-threshold) printf 'Reduce duplication or raise the threshold input.' ;;
    health-min-score)      printf 'Improve the health score or lower the min-score input.' ;;
    health-min-severity)   printf 'Fix the findings or raise the min-severity input.' ;;
    security)              printf 'Review the introduced candidates, or unset security-gate.' ;;
    stale-baseline)        printf 'Re-save the baseline, or set fail-on-stale-baseline: false.' ;;
    type-aware-require)    printf 'Install the semantic sidecar, or set type-aware-require: best-effort.' ;;
    parse-error)           printf 'Fix the syntax, or remove failOnParseError and --fail-on-parse-error.' ;;
    guardrail-weakening)   printf 'Restore the guardrail, or remove failOnWeakening and --fail-on-weakening.' ;;
    stale-threshold-override) printf 'Remove or update the listed entries, or remove failOnStaleThresholdOverride and --fail-on-stale-threshold-override.' ;;
  esac
}

# Comma-separated, and empty rather than a stray comma when nothing qualified.
join_gate_names() {
  local out=""
  for name in "$@"; do
    [ -z "$name" ] && continue
    out="${out:+${out},}${name}"
  done
  printf '%s' "$out"
}

record_gate_failure() {
  local gate=$1 detail remedy line
  # The two gates that shipped before the index keep their exact wording: both
  # are user-facing strings a repository may already match on.
  case "$gate" in
    stale-baseline)
      # A bare-run section baseline brings its own line, and the `baseline`
      # line below joins it only when that baseline tripped the gate too.
      if [ ${#BARE_SECTION_GATE_FAILURES[@]} -gt 0 ]; then
        GATE_FAILURES+=("${BARE_SECTION_GATE_FAILURES[@]}")
        if [ "${BASELINE_GATE_TRIPS:-}" != "true" ]; then
          return
        fi
      fi
      # The gate also trips on a file this command cannot read as its own, whose
      # counts are all zero: re-saving is not the remedy there, and "0 of 0
      # entries matched nothing" names nothing the reader can act on.
      if [ "${BASELINE_UNRECOGNISED:-}" = "true" ] && [ -n "${BASELINE_SAVED_BY:-}" ]; then
        GATE_FAILURES+=("Fallow baseline gate failed: \`fallow ${BASELINE_SAVED_BY}\` saved the baseline ${RESOLVED_BASELINE:-passed to this run}, so it suppresses nothing. Point the baseline input at this command's own baseline, or set fail-on-stale-baseline: false.")
        return
      fi
      if [ "${BASELINE_UNRECOGNISED:-}" = "true" ]; then
        GATE_FAILURES+=("Fallow baseline gate failed: the baseline ${RESOLVED_BASELINE:-passed to this run} has no entries this command recognises, so it suppresses nothing. Point the baseline input at this command's own baseline, or set fail-on-stale-baseline: false.")
        return
      fi
      if [ "${BASELINE_STALE_ENTRIES:-0}" = "0" ] && [ "${BASELINE_TIGHTENABLE_ENTRIES:-0}" -gt 0 ] 2> /dev/null; then
        GATE_FAILURES+=("Fallow baseline gate failed: ${BASELINE_TIGHTENABLE_ENTRIES} of ${BASELINE_ENTRIES} entries in ${RESOLVED_BASELINE:-the loaded baseline} can be tightened to a lower severity. Run \`fallow baselines prune\`, or set fail-on-stale-baseline: false.")
      elif [ "${BASELINE_TIGHTENABLE_ENTRIES:-0}" -gt 0 ] 2> /dev/null; then
        GATE_FAILURES+=("Fallow baseline gate failed: ${BASELINE_STALE_ENTRIES} of ${BASELINE_ENTRIES} entries in ${RESOLVED_BASELINE:-the loaded baseline} matched nothing this run, and ${BASELINE_TIGHTENABLE_ENTRIES} can be tightened to a lower severity. Run \`fallow baselines prune\`, or set fail-on-stale-baseline: false.")
      else
        GATE_FAILURES+=("Fallow baseline gate failed: ${BASELINE_STALE_ENTRIES} of ${BASELINE_ENTRIES} entries in ${RESOLVED_BASELINE:-the loaded baseline} matched nothing this run. Re-save the baseline, or set fail-on-stale-baseline: false.")
      fi
      return
      ;;
    type-aware-require)
      GATE_FAILURES+=("Type-aware completeness gate failed because semantic analysis was unavailable or partial.")
      return
      ;;
  esac
  detail=$(gate_detail "$gate")
  remedy=$(gate_remedy "$gate")
  line="Fallow ${gate} gate failed"
  [ -n "$detail" ] && line="${line}: ${detail}"
  line="${line}."
  [ -n "$remedy" ] && line="${line} ${remedy}"
  GATE_FAILURES+=("$line")
  if [ "$gate" = "security" ]; then
    SECURITY_GATE_FAILED=true
  fi
}

# On the bare combined run, the CLI enforces `duplication-threshold` only
# through `--fail-on-issues`, and that flag can arrive through `args:`. The
# `fail-on-issues` input stays authoritative for it, so such a verdict fails
# the job only when that input is true.
combined_gate_needs_fail_on_issues() {
  [ -z "${INPUT_COMMAND:-}" ] \
    && [ "$1" = "duplication-threshold" ] \
    && [ "${INPUT_FAIL_ON_ISSUES:-}" != "true" ]
}

# Classify every gate the envelope reports. `skipped` is neither a pass nor a
# failure: the gate stood down (a change-scoped baseline, `--report-only`, a
# security advisory shadowed by a configured gate), and #2674 established that
# a gate a repository asked for and did not get is worth a warning.
classify_gate() {
  local gate=$1 status=$2 enforced=$3
  case "$status" in
    fail)
      GATE_FAILED_NAMES+=("$gate")
      if gate_is_owned "$gate" && [ "$enforced" = "true" ] \
        && ! combined_gate_needs_fail_on_issues "$gate"; then
        record_gate_failure "$gate"
      elif [ "$gate" = "error-severity-findings" ] || [ "$gate" = "health-findings" ] || [ "$gate" = "audit-verdict" ] || [ "$gate" = "duplication-findings" ]; then
        # These four gates are governed by fail-on-issues rather than by an
        # input of their own. `error-severity-findings`, `health-findings`
        # and `audit-verdict` are default exit rules, so every envelope
        # carries them. `duplication-findings` is not a default rule: only
        # `--fail-on-issues` or `--ci` in `args:` arms it.
        # The count gate below owns all four. It reads the error count of
        # `error-severity-findings`, applies `audit-verdict`, counts clone
        # groups for `duplication-findings`, and stands down when
        # `health-findings` is skipped. An audit job
        # with fail-on-issues: false is a deliberate reporting configuration.
        # All four are reported in the outputs and never in the log.
        :
      elif gate_is_owned "$gate" && [ "$enforced" = "true" ]; then
        # Only the combined `duplication-threshold` entry reaches this branch:
        # `--fail-on-issues` in `args:` enforced it, and the `fail-on-issues`
        # input is not true (see `combined_gate_needs_fail_on_issues`).
        local detail
        detail=$(gate_detail "$gate")
        echo "::warning::Fallow ${gate} gate reports a failure${detail:+: ${detail}}. It does not fail this job: the combined run enforces that gate through fail-on-issues, and that input is not true."
      elif gate_is_owned "$gate"; then
        # The input asked for the gate, and the CLI still reports the verdict
        # as unenforced. That is the CLI saying this run could not have exited
        # on it: `health --report-only` clamps every gate, and combined mode
        # without `--fail-on-issues` collapses every gate but the baseline,
        # regression, type-aware and parse-error ones. Honour it,
        # and say which it was rather than blaming the input.
        local detail
        detail=$(gate_detail "$gate")
        echo "::warning::Fallow ${gate} gate reports a failure${detail:+: ${detail}}. It does not fail this job: this run does not enforce that gate (combined mode and --report-only both report without enforcing). Run the dedicated command to gate on it."
      else
        local detail
        detail=$(gate_detail "$gate")
        echo "::warning::Fallow ${gate} gate reports a failure${detail:+: ${detail}}. It does not fail this job, because its input is not set."
      fi
      ;;
    warn)
      GATE_WARNED_NAMES+=("$gate")
      echo "::warning::Fallow ${gate} gate reports a warning."
      ;;
    skipped)
      GATE_SKIPPED_NAMES+=("$gate")
      if gate_is_owned "$gate"; then
        echo "::warning::Fallow ${gate} gate stood down, so the run it was asked to judge was not judged."
      else
        echo "::notice::Fallow ${gate} gate stood down."
      fi
      ;;
    pass)
      GATE_PASSED_NAMES+=("$gate")
      ;;
    *)
      # The status set is open. A value this build does not recognise is
      # reported rather than silently counted as a pass, matching what
      # `fallow report` does with the same envelope.
      GATE_WARNED_NAMES+=("$gate")
      echo "::warning::Fallow ${gate} gate reported an unrecognised status '${status}'. Upgrade the action, or read gate_outcomes directly."
      ;;
  esac
}

if [ "$HAS_GATE_OUTCOMES" = "true" ]; then
  while IFS= read -r gate_entry; do
    [ -z "$gate_entry" ] && continue
    gate_key=${gate_entry%% *}
    gate_name_is_safe "$gate_key" || continue
    # The stale-baseline gate is owned by the #2674 machinery below, which
    # judges the unscoped re-read rather than this envelope. On a pull request
    # the primary run is change-scoped and reports `skipped`, so classifying it
    # here would print a stand-down beside that block's own error and list the
    # gate in both gates_skipped and gates_failed.
    if [ "$gate_key" = "stale-baseline" ] \
      && { [ -n "${RESOLVED_BASELINE:-}" ] || bare_run_has_section_baseline; }; then
      continue
    fi
    classify_gate "$gate_key" "$(read_gate_member "$gate_key" status)" "$(read_gate_member "$gate_key" enforced)"
  done < <(jq_debug -r '(.gate_outcomes // {}) | keys[]?' "$RESULTS_FILE" || true)
else
  # A pinned binary older than the gate index. Read the feature-local field each
  # gate already published, and fail OPEN for the three that never had one. The
  # fallback warning is scoped to gates whose input was actually set, so a
  # pinned user configuring nothing sees nothing.
  FALLBACK_UNAVAILABLE=()
  if gate_is_owned regression; then
    if jq -e '(.regression.exceeded // .check.regression.exceeded) == true' "$RESULTS_FILE" > /dev/null 2>&1; then
      classify_gate regression fail true
    fi
  fi
  if gate_is_owned security; then
    if jq -e '.gate.verdict == "fail"' "$RESULTS_FILE" > /dev/null 2>&1; then
      classify_gate security fail true
    fi
  fi
  for fallback_gate in duplication-threshold health-min-score health-min-severity; do
    if gate_is_owned "$fallback_gate"; then
      FALLBACK_UNAVAILABLE+=("$fallback_gate")
    fi
  done
  if [ ${#FALLBACK_UNAVAILABLE[@]} -gt 0 ]; then
    echo "::warning::Fallow did not publish gate verdicts, so $(IFS=', '; echo "${FALLBACK_UNAVAILABLE[*]}") could not be checked. Upgrade the version input to 3.27.0 or later."
  fi
fi

# The mutation step ran before this step and wrote its own gate entry. The
# gate outputs list it, but the mutation result step fails the job for it, so
# a failed mutation gate is not a failure of this step.
MUTATION_GATE_ENFORCED=""
MUTATION_COVERAGE_GATE_ENFORCED=""
merge_mutation_gate() {
  local report=${FALLOW_MUTATION_RESULTS_FILE:-} gate status enforced
  [ -n "$report" ] && [ -s "$report" ] || return 0
  for gate in mutation-min-score mutation-min-coverage; do
    status=$(jq_debug -r --arg gate "$gate" '
      if .kind == "mutation" and (.gate_outcomes[$gate] | type) == "object"
      then (.gate_outcomes[$gate].status // "" | tostring) else "" end
    ' "$report" || true)
    [ -n "$status" ] || continue
    enforced=$(jq_debug -r --arg gate "$gate" '.gate_outcomes[$gate].enforced == true' "$report" || true)
    if [ "$enforced" = "true" ]; then
      case "$gate" in
        mutation-min-score) MUTATION_GATE_ENFORCED=true ;;
        mutation-min-coverage) MUTATION_COVERAGE_GATE_ENFORCED=true ;;
      esac
    fi
    case "$status" in
      fail) GATE_FAILED_NAMES+=("$gate") ;;
      pass|skipped) classify_gate "$gate" "$status" "$enforced" ;;
      *) classify_gate "$gate" unrecognised "$enforced" ;;
    esac
  done
}
merge_mutation_gate

# The stale-baseline gate keeps its own #2674 derivation, because on a pull
# request it reads the unscoped re-read's envelope rather than the primary one.
if [ "$STALE_BASELINE_GATE_FAILED" = "true" ]; then
  case " ${GATE_FAILED_NAMES[*]:-} " in
    *" stale-baseline "*) ;;
    *) GATE_FAILED_NAMES+=("stale-baseline") ;;
  esac
  gate_already_recorded=false
  for existing in "${GATE_FAILURES[@]:-}"; do
    case "$existing" in
      "Fallow baseline gate failed"*) gate_already_recorded=true ;;
    esac
  done
  if [ "$gate_already_recorded" = "false" ]; then
    record_gate_failure stale-baseline
  fi
fi

if [ "$TYPE_AWARE_COMPLETENESS_FAILED" = "true" ]; then
  case " ${GATE_FAILED_NAMES[*]:-} " in
    *" type-aware-require "*) ;;
    *)
      GATE_FAILED_NAMES+=("type-aware-require")
      record_gate_failure type-aware-require
      ;;
  esac
fi

# --- Degraded analysis (issue #2686) ---
#
# One aggregated warning rather than one per kind: GitHub caps annotations at
# ten per level per step, and thirteen kinds would silently drop the tail while
# competing with the baseline advisory for the same budget.
ANALYSIS_DEGRADED=false
DEGRADED_SUMMARY=$(jq_debug -r '
  [ (.workspace_diagnostics // .dead_code.workspace_diagnostics // [])[] | select(.degrades_analysis == true) ]
  | group_by(.kind)
  | map("\(.[0].kind) (\(length))")
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$DEGRADED_SUMMARY" ]; then
  ANALYSIS_DEGRADED=true
  echo "::warning::Fallow ran with degraded inputs: ${DEGRADED_SUMMARY}. Some findings or scores were computed over less than the whole project, or from an input that did not load."
fi
# --- Requested checks whose rule is off (issue #4067) ---
#
# This step runs fallow with `--quiet --format json`, so the stderr note never
# reaches the job log. The kind does not degrade the analysis, so the block
# above skips it. One aggregated line, for the same annotation budget.
REQUESTED_RULES_OFF=$(jq_debug -r '
  [ (.workspace_diagnostics // .dead_code.workspace_diagnostics // [])[] | select(.kind == "requested-rule-off") | "\(.rule) (\(.flag))" ]
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$REQUESTED_RULES_OFF" ]; then
  echo "::warning::Fallow did not run these requested checks because their rules are off in config: ${REQUESTED_RULES_OFF}. Set each rule to error or warn to run the check."
fi
# --- Requests the run could not apply (issues #2687, #2688) ---
#
# The CLI writes this to stderr too, and this step replays stderr as
# ::debug:: (see below), which nobody reads without ACTIONS_STEP_DEBUG. The
# envelope is the channel that survives `--quiet --format json`, which is how
# this step always invokes fallow.
#
# One aggregated warning, for the same annotation-budget reason as the
# degraded-analysis block above. Honoured requests are deliberately not named:
# the interesting fact is a report that is wider than what was asked for.
#
# Selected on `affects == "scope"`, never on a name list. The object also
# carries requests that produce a file beside the report (`sarif-file`), whose
# failure says nothing about the report's scope; warning "the findings below
# cover more of the project" for one of those states the opposite of what
# happened, and the SARIF-absence warning below already owns that case. A
# request name added in a later release carries its own class, so this selector
# keeps saying the right thing about it.
REQUESTS_UNAPPLIED=$(jq_debug -r '
  [ (.request_outcomes // {}) | to_entries[]
    | select(.value.status != "applied" and .value.affects == "scope")
    | if .value.reason then "\(.key) (\(.value.reason))" else .key end ]
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$REQUESTS_UNAPPLIED" ]; then
  echo "::warning::Fallow could not apply: ${REQUESTS_UNAPPLIED}. The findings below cover more of the project than was requested, so do not read this run as scoped to the change."
fi
# The opposite shape, and the one a green report cannot state for itself: a
# narrowing request that DID apply, over a scope it measured as empty. Every
# finding then filters out, so the clean report below covered nothing (issue
# #2734). Keyed on `scope_size == 0` beside `status == "applied"`, so a binary
# that publishes no such member says nothing here.
REQUESTS_EMPTY_SCOPE=$(jq_debug -r '
  [ (.request_outcomes // {}) | to_entries[]
    | select(.value.status == "applied" and .value.affects == "scope" and .value.scope_size == 0)
    | .key ]
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$REQUESTS_EMPTY_SCOPE" ]; then
  echo "::warning::Fallow applied ${REQUESTS_EMPTY_SCOPE} over an empty scope, so no finding could survive it and the report below is clean because nothing was analyzable. Check the diff or ref this run was given before reading it as a clean result."
fi

# --- Config patterns that matched nothing (#2959) ---
#
# An `ignoreFindings` pattern or an `ignoreDependencies` glob that matched
# nothing has no effect, which usually means a typo. The CLI prints this on
# stderr, which `--quiet` removes, and the sticky comment and the review
# summary carry it only when they are posted. The envelope reaches every run,
# so this one aggregated warning does too. Both envelope places are read,
# because audit keeps the dead-code diagnostics under `dead_code`.
UNMATCHED_CONFIG_PATTERNS=$(jq_debug -r '
  [ ((.workspace_diagnostics // []), (.dead_code.workspace_diagnostics // []))[]
    | select(.kind == "ignore-findings-pattern-unmatched" or .kind == "ignore-dependencies-glob-unmatched")
    | "\(if .kind == "ignore-findings-pattern-unmatched" then "ignoreFindings" else "ignoreDependencies" end) \(.pattern // "" | gsub("%"; "%25") | gsub("\r"; "%0D") | gsub("\n"; "%0A"))" ]
  | unique
  | join(", ")
' "$RESULTS_FILE" || true)
if [ -n "$UNMATCHED_CONFIG_PATTERNS" ]; then
  echo "::warning::Fallow config entries matched nothing in this run, so they have no effect: ${UNMATCHED_CONFIG_PATTERNS}. Fix a typo, or remove the entry from the config."
fi

if jq -e '[ (.workspace_diagnostics // .dead_code.workspace_diagnostics // [])[] | select(.kind == "no-source-files-analyzed") ] | length > 0' "$RESULTS_FILE" > /dev/null 2>&1; then
  EMPTY_ANALYSIS_MESSAGE="Fallow analyzed no source file at all, so every count this run reports is zero because nothing was measured, not because the project is clean. Check the analysis root, ignorePatterns, and any path or workspace filter."
  if [ "${INPUT_FAIL_ON_EMPTY_ANALYSIS:-}" = "true" ]; then
    GATE_FAILURES+=("$EMPTY_ANALYSIS_MESSAGE")
  else
    echo "::warning::${EMPTY_ANALYSIS_MESSAGE} Set fail-on-empty-analysis: true to fail the job on this."
  fi
fi

# --- Analyze-once SARIF generation ---

valid_sarif() {
  [ -s "$1" ] && jq -e '
    .version == "2.1.0"
    and (.runs | type == "array")
    and all(.runs[]?; ((.results // []) | type == "array"))
  ' "$1" > /dev/null 2>&1
}

if { [ "${INPUT_FORMAT:-}" = "sarif" ] || [ "${INPUT_SARIF:-}" = "true" ]; } && \
   [ "$INPUT_COMMAND" != "fix" ] && \
   ! valid_sarif "$SARIF_FILE"; then
  # Render the saved JSON envelope instead of running semantic analysis again.
  # A valid SARIF run with zero results is required to clear stale alerts.
  if [ "$HAS_NATIVE_REPORT" = "true" ]; then
    REPORT_ARGS=(report --from "$RESULTS_FILE" --root "$INPUT_ROOT" --quiet --format sarif)
    [ -n "${INPUT_CONFIG:-}" ] && REPORT_ARGS+=(--config "$INPUT_CONFIG")
    # Appended rather than discarded: the re-render is the last chance to
    # produce the artefact, so the reason it failed is the only useful thing
    # left. The stderr replay below picks it up (issue #2690).
    fallow "${REPORT_ARGS[@]}" > "$SARIF_FILE" 2>> "$STDERR_FILE" || true
  fi
  if ! valid_sarif "$SARIF_FILE"; then
    # Compatibility path for pinned binaries that either lack `report` or
    # support `report` without saved-envelope SARIF rendering.
    SARIF_ARGS=()
    skip_next=false
    for ((index = 0; index < ${#ARGS[@]}; index++)); do
      arg=${ARGS[$index]}
      if [ "$skip_next" = "true" ]; then
        skip_next=false
        continue
      fi
      if [ "$arg" = "--sarif-file" ]; then
        skip_next=true
        continue
      fi
      SARIF_ARGS+=("$arg")
      if [ "$arg" = "--format" ]; then
        index=$((index + 1))
        SARIF_ARGS+=("sarif")
      fi
    done
    fallow "${SARIF_ARGS[@]}" "${EXTRA_ARGS[@]}" > "$SARIF_FILE" 2>> "$STDERR_FILE" || true
  fi
  if ! valid_sarif "$SARIF_FILE"; then
    # A missing artefact keeps the step green and uploads nothing, so code
    # scanning silently stops receiving alerts. Driven by file absence rather
    # than by the envelope, so it also fires for a pinned older binary that
    # publishes no `request_outcomes` (issue #2690).
    # Root only: `--sarif-file` is rejected for command: audit, which is the one
    # envelope with a nested dead_code section, so there is no second carrier.
    SARIF_FILE_REASON=$(jq_debug -r '
      (.request_outcomes // {})["sarif-file"]
      | if . == null or .status == "applied" then empty else (.message // .reason) end
    ' "$RESULTS_FILE" || true)
    echo "::warning::Fallow produced no SARIF document, so this run uploads nothing and code scanning keeps the alerts from the previous upload.${SARIF_FILE_REASON:+ ${SARIF_FILE_REASON}} Check the earlier log lines for the cause, or drop format: sarif if code scanning is not wanted."
    rm -f "$SARIF_FILE"
  fi
fi

# Never expose a malformed renderer artifact to the upload step.
if [ -f "$SARIF_FILE" ] && ! valid_sarif "$SARIF_FILE"; then
  rm -f "$SARIF_FILE"
fi

# --- Surface warnings from stderr ---

if [ -s "$STDERR_FILE" ]; then
  while IFS= read -r line; do
    echo "::debug::$(escape_command_data "$line")"
  done < "$STDERR_FILE"
fi

# --- Extract verdict / gate (audit only) and issue count ---
# Audit's verdict (pass/warn/fail) is the load-bearing severity-aware signal:
# warn means "warn-tier issues only, do not fail CI". Threshold step gates on
# verdict for audit; raw issue counts only gate non-audit commands.

VERDICT=""
GATE=""
if [ "$INPUT_COMMAND" = "audit" ]; then
  VERDICT=$(jq -r '.verdict // ""' "$RESULTS_FILE")
  GATE=$(jq -r '.attribution.gate // ""' "$RESULTS_FILE")
elif [ "$INPUT_COMMAND" = "security" ]; then
  GATE=$(jq -r '.gate.mode // ""' "$RESULTS_FILE")
fi

# An audit with no changed file judges nothing, so its pass verdict is no
# evidence. A push to the default branch causes this: without a pull request
# base, the CLI compares HEAD with the default branch, which is HEAD itself.
if [ "$INPUT_COMMAND" = "audit" ] \
  && [ "$(jq_debug -r '.changed_files_count | numbers | tostring' "$RESULTS_FILE")" = "0" ]; then
  AUDIT_BASE_REF=$(jq_debug -r '.base_ref // "its base" | tostring' "$RESULTS_FILE")
  AUDIT_EMPTY_HINT="The pull request base and HEAD have no file difference."
  if [ -z "${INPUT_CHANGED_SINCE:-}" ]; then
    AUDIT_EMPTY_HINT="This run has no pull request base. Run the audit on pull_request events, or set changed-since to the ref to compare with."
  fi
  echo "::warning::Fallow audit compared no changed files against $(escape_command_data "$AUDIT_BASE_REF"), so its $(escape_command_data "${VERDICT:-pass}") verdict checked nothing. ${AUDIT_EMPTY_HINT}"
fi

# A loaded health baseline filters the findings, but
# summary.functions_above_threshold still counts the functions it accepts.
# remaining_findings is the count after the baseline and before --top, so
# it is the count when a baseline is loaded.
case "$INPUT_COMMAND" in
  dead-code|check|architecture) ISSUES=$(jq -r '.total_issues' "$RESULTS_FILE") ;;
  dupes)           ISSUES=$(jq -r '.stats.clone_groups' "$RESULTS_FILE") ;;
  health)          ISSUES=$(jq -r '((.summary.baseline_staleness.remaining_findings // .summary.functions_above_threshold // 0) + ((.runtime_coverage.findings // []) | map(select(.verdict == "safe_to_delete" or .verdict == "review_required" or .verdict == "low_traffic")) | length) + ((.styling_findings // []) | map(select(.effective_severity == "error")) | length))' "$RESULTS_FILE") ;;
  audit)           ISSUES=$(jq -r 'if (.attribution.gate // "new-only") == "all" then ((.summary.dead_code_issues // 0) + (.summary.complexity_findings // 0) + (.summary.duplication_clone_groups // 0) + ((.complexity.styling_findings // []) | length) + (.attribution.diff_risk_introduced // 0)) else ((.attribution.dead_code_introduced // 0) + (.attribution.complexity_introduced // 0) + (if (.attribution.worsened // "warn") == "error" then (.attribution.complexity_worsened // 0) else 0 end) + (.attribution.duplication_introduced // 0) + (.attribution.styling_introduced // 0) + (.attribution.diff_risk_introduced // 0)) end' "$RESULTS_FILE") ;;
  security)        ISSUES=$(jq -r 'if .gate then (.gate.new_count // 0) else (.summary.security_findings // ((.security_findings // []) | length)) end' "$RESULTS_FILE") ;;
  fix)             ISSUES=$(jq -r '(.fixes | length)' "$RESULTS_FILE") ;;
  "")              ISSUES=$(jq -r '((.check.total_issues // 0) + (((.dupes.clone_groups // []) | length) + (.dupes.clone_groups_omitted // 0)) + (.health.summary.baseline_staleness.remaining_findings // .health.summary.functions_above_threshold // 0) + ((.health.runtime_coverage.findings // []) | map(select(.verdict == "safe_to_delete" or .verdict == "review_required" or .verdict == "low_traffic")) | length))' "$RESULTS_FILE") ;;
esac

if ! [[ "$ISSUES" =~ ^[0-9]+$ ]]; then
  echo "::error::Unexpected issue count: ${ISSUES}"
  exit 2
fi

# The count that fail-on-issues gates on follows rule severity, the same as the
# CLI exit code. For dead code, the CLI publishes the number of findings whose
# rule is `error` as `gate_outcomes["error-severity-findings"].observed`. A
# finding whose rule is `warn` stays in `issues` and in the advisory line, and
# does not fail the job. Fallow 3.29.0 to 3.31.x publish the entry without
# `observed`: a `pass` status there means 0 findings at error severity. A
# `fail` status without `observed`, or a fallow older than 3.29.0 with no such
# entry, gates on the full count. The other commands keep `issues` as the count.
ERROR_SEVERITY_OBSERVED='.gate_outcomes | objects | .["error-severity-findings"] | objects | ((.observed | numbers | floor) // (select(.status == "pass") | 0))'
case "$INPUT_COMMAND" in
  dead-code|check|architecture)
    GATE_ISSUES=$(jq_debug -r "(${ERROR_SEVERITY_OBSERVED}) // .total_issues" "$RESULTS_FILE") ;;
  "")
    # Only the dead-code part of the bare run changes. Clone groups and
    # health findings keep their count.
    GATE_ISSUES=$(jq_debug -r --argjson issues "$ISSUES" \
      "\$issues - (.check.total_issues // 0) + ((${ERROR_SEVERITY_OBSERVED}) // .check.total_issues // 0)" \
      "$RESULTS_FILE") ;;
  *) GATE_ISSUES=$ISSUES ;;
esac
if ! [[ "$GATE_ISSUES" =~ ^[0-9]+$ ]]; then
  echo "::error::Unexpected issue count at error severity: ${GATE_ISSUES}"
  exit 2
fi
# Name the error count in the failure when warn findings are also present.
GATE_ISSUES_LABEL=""
if [ "$GATE_ISSUES" != "$ISSUES" ]; then
  GATE_ISSUES_LABEL=" at error severity (${ISSUES} in total)"
fi

{
  printf '%s\n' \
    "issues=${ISSUES}" \
    "results=${RESULTS_FILE}" \
    "command=${INPUT_COMMAND}" \
    "verdict=${VERDICT}" \
    "gate=${GATE}" \
    "baseline_entries=${BASELINE_ENTRIES}" \
    "baseline_matched=${BASELINE_MATCHED}" \
    "baseline_stale_entries=${BASELINE_STALE_ENTRIES}" \
    "baseline_tightenable_entries=${BASELINE_TIGHTENABLE_ENTRIES}" \
    "baseline_advisory=${BASELINE_ADVISORY}" \
    "baseline_change_scoped=${BASELINE_CHANGE_SCOPED}" \
    "baseline_scope_reasons=${BASELINE_SCOPE_REASONS}" \
    "baseline_unrecognised=${BASELINE_UNRECOGNISED}" \
    "baseline_saved_by=${BASELINE_SAVED_BY}" \
    "baseline_gate_trips=${BASELINE_GATE_TRIPS}" \
    "gates_failed=$(join_gate_names "${GATE_FAILED_NAMES[@]:-}")" \
    "gates_warned=$(join_gate_names "${GATE_WARNED_NAMES[@]:-}")" \
    "gates_skipped=$(join_gate_names "${GATE_SKIPPED_NAMES[@]:-}")" \
    "gates_passed=$(join_gate_names "${GATE_PASSED_NAMES[@]:-}")" \
    "analysis_degraded=${ANALYSIS_DEGRADED}" \
    "requests_unapplied=${REQUESTS_UNAPPLIED}"
  # A path is free text. The input check above rejects a control character, and
  # the delimiter form keeps the file format intact for any value.
  write_delimited_output "baseline_path" "${RESOLVED_BASELINE:-}"
  if [ -f "$SARIF_FILE" ]; then
    printf '%s\n' "sarif=${SARIF_FILE}"
  fi
} >> "$GITHUB_OUTPUT"

# One accumulator for every failure reason, so none can hide another and the
# documented exit 8 cannot be downgraded by a later step. Everything above has
# already published its outputs and artifacts, so the downstream steps still
# run; this is the last thing the script does.
#
# The count gate lives here too. An inline `run:` block in action.yml that
# returns early when `fail-on-issues` is not true makes the security gate
# unreachable for anyone who sets `fail-on-issues: false` (issue #2685).
COUNT_FAILURES_BEFORE=${#GATE_FAILURES[@]}
if [ "${INPUT_FAIL_ON_ISSUES:-}" = "true" ]; then
  if [ "$INPUT_COMMAND" = "audit" ]; then
    # Audit gates on rule severity. The verdict already encodes the gate
    # decision: pass means no issues, warn means warn-tier only and does not
    # fail, fail means error-tier. Counting introduced findings instead would
    # re-introduce the bug issue #302 was filed to fix.
    if [ "$VERDICT" = "fail" ]; then
      GATE_FAILURES+=("Fallow audit failed (gate: ${INPUT_GATE:-new-only}, ${ISSUES} finding(s) at error severity in changed files).")
    fi
  elif [ "$GATE_ISSUES" -gt 0 ] \
    && [ "$(read_gate_member health-findings status)" != "skipped" ] \
    && { [ "$INPUT_COMMAND" != "health" ] || [ "$(read_gate_member health-findings enforced)" != "false" ]; }; then
    # `--min-score` turns the CLI's findings rule off ("complexity findings
    # become informational"), and `--report-only` keeps standalone health
    # unenforced (`enforced: false`). Counting them here would fail a run the
    # CLI deliberately passed, which is the inversion issue #2682 describes.
    case "$INPUT_COMMAND" in
      dead-code|check) GATE_FAILURES+=("Fallow found $(count_noun "$GATE_ISSUES" "unused code issue" "unused code issues")${GATE_ISSUES_LABEL}.") ;;
      architecture)    GATE_FAILURES+=("Fallow found $(count_noun "$GATE_ISSUES" "architecture issue" "architecture issues")${GATE_ISSUES_LABEL}.") ;;
      dupes)           GATE_FAILURES+=("Fallow found $(count_noun "$ISSUES" "clone group" "clone groups").") ;;
      health)          GATE_FAILURES+=("Fallow found $(count_noun "$ISSUES" "health finding" "health findings").") ;;
      security)        GATE_FAILURES+=("Fallow found $(count_noun "$ISSUES" "security candidate" "security candidates").") ;;
      fix)             GATE_FAILURES+=("Fallow found $(count_noun "$ISSUES" "fixable issue" "fixable issues").") ;;
      "")              GATE_FAILURES+=("Fallow found $(count_noun "$GATE_ISSUES" issue issues)${GATE_ISSUES_LABEL}.") ;;
    esac
  fi
fi

# The advisory count line, for runs whose count produced no error. Keying on
# `fail-on-issues` alone left two paths reporting the count neither way: a
# health run with `min-score` set, where the count gate stands down because the
# CLI turned its own findings rule off, and an audit run whose verdict is `warn`,
# which the count gate deliberately does not fail on.
if [ "$ISSUES" -gt 0 ] && [ ${#GATE_FAILURES[@]} -eq "$COUNT_FAILURES_BEFORE" ]; then
  case "$INPUT_COMMAND" in
    dead-code|check) echo "::warning::Fallow found $(count_noun "$ISSUES" "unused code issue" "unused code issues")" ;;
    architecture)    echo "::warning::Fallow found $(count_noun "$ISSUES" "architecture issue" "architecture issues")" ;;
    dupes)           echo "::warning::Fallow found $(count_noun "$ISSUES" "clone group" "clone groups")" ;;
    health)          echo "::warning::Fallow found $(count_noun "$ISSUES" "complex function" "complex functions")" ;;
    audit)           echo "::warning::Fallow audit found $(count_noun "$ISSUES" "introduced issue" "introduced issues") in changed files" ;;
    security)        echo "::warning::Fallow found $(count_noun "$ISSUES" "security candidate" "security candidates")" ;;
    fix)             echo "::warning::Fallow proposed $(count_noun "$ISSUES" fix fixes)" ;;
    "")              echo "::warning::Fallow found $(count_noun "$ISSUES" issue issues)" ;;
  esac
fi

if [ ${#GATE_FAILURES[@]} -gt 0 ]; then
  for failure in "${GATE_FAILURES[@]}"; do
    echo "::error::${failure}"
  done
  # 8 is the documented security-gate exit and outranks the generic 1, so a run
  # that trips the security gate keeps reporting 8 however many other gates
  # tripped alongside it.
  if [ "$SECURITY_GATE_FAILED" = "true" ]; then
    exit 8
  fi
  exit 1
fi
