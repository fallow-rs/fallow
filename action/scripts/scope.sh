#!/usr/bin/env bash
# Resolve the change scope of the job once, before the mutation run and the
# analysis: the effective changed-since ref, a merge base on a shallow clone,
# the changed files and the unified diff. The step also validates
# artifacts-dir.
#
# The step writes only to the scope directory ($RUNNER_TEMP/fallow-scope, or
# ${TMPDIR:-/tmp}/fallow-scope) and to .git (fetch). It never writes to the
# worktree, because the mutation run refuses a dirty worktree. The paths in the
# diff and in the changed-files list are relative to INPUT_ROOT.
#
# Exports through $GITHUB_ENV:
#   FALLOW_SCOPE_CHANGED_SINCE  effective changed-since ref (empty: unscoped)
#   FALLOW_DIFF_FILE            user diff-file, or the scope diff (when made)
#   FALLOW_CHANGED_FILES_FILE   scope changed-files list (when made)
#   FALLOW_ARTIFACTS_DIR        validated artifacts-dir
#   FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE  true when the GitHub API failed
#   FALLOW_SCOPE_WHOLE_PROJECT  true when a config change removed the automatic
#                               scope, so the PR comment does not use the diff
#
# analyze.sh sources this file for the shared helpers. When the scope step did
# not run (FALLOW_SCOPE_CHANGED_SINCE is unset), analyze.sh calls
# fallow_scope_main in its own process.
#
# Env: INPUT_ROOT, INPUT_CHANGED_SINCE, INPUT_AUTO_CHANGED_SINCE,
# INPUT_DIFF_FILE (or FALLOW_DIFF_FILE), INPUT_ARTIFACTS_DIR, INPUT_COMMAND,
# INPUT_BASELINE, INPUT_SAVE_BASELINE, INPUT_ARGS, INPUT_CONFIG, PR_BASE_SHA,
# MERGE_GROUP_BASE_SHA, PR_NUMBER, EVENT_NAME, GH_REPO, GH_TOKEN,
# GITHUB_WORKSPACE.

# shellcheck source=artifacts.sh
. "$(dirname -- "${BASH_SOURCE[0]}")/artifacts.sh"
# shellcheck source=workflow-command.sh
. "$(dirname -- "${BASH_SOURCE[0]}")/workflow-command.sh"

# Replay a captured stderr file into the step log as ::debug:: lines, then
# remove the file. A discarded stderr is why a degraded change scope, a
# truncated envelope or a failed Git command reaches the log with no
# cause (issues #2673, #2704, #2740). ::debug:: keeps a green run quiet: the
# lines appear only when the command wrote something, and only for a run with
# ACTIONS_STEP_DEBUG.
replay_stderr_as_debug() {
  local file=$1 label=$2
  if [ -s "$file" ]; then
    while IFS= read -r line; do
      echo "::debug::${label}: $(escape_command_data "$line")" >&2
    done < "$file"
  fi
  rm -f "$file"
}

contains_ascii_control() {
  local LC_ALL=C
  local value=$1
  [[ "$value" =~ [[:cntrl:]] ]]
}

fallow_scope_dir() {
  printf '%s/fallow-scope\n' "${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
}

# The value reaches `mkdir`, `$GITHUB_ENV` and artifact paths, so it must stay
# a single relative line inside the workspace.
fallow_scope_validate_artifacts_dir() {
  local dir=$1
  if [[ "$dir" = /* ]] || [[ "$dir" = -* ]] || \
     [[ "$dir" == *$'\n'* ]] || [[ "$dir" == *$'\r'* ]] || \
     [[ "$dir" =~ (^|/)\.\.(/|$) ]]; then
    echo "::error::artifacts-dir must be a relative path inside the workspace, got: ${dir}"
    return 1
  fi
}

# The `baselines` section of the config, as `fallow config show` prints it. The CLI
# reads these paths without a flag, so a job whose config names a baseline
# loads it although no baseline input is set. Read once per process.
#
# Returns 1 when `fallow config show` fails, for example with an invalid config. CONFIG_BASELINES_ERROR then holds its message.
# The token is removed because the command needs no network.
CONFIG_BASELINES_STATE=""
CONFIG_BASELINES_JSON=""
CONFIG_BASELINES_ERROR=""
load_config_baselines() {
  case "$CONFIG_BASELINES_STATE" in
    ok) return 0 ;;
    failed) return 1 ;;
  esac
  local -a cmd=(fallow config show --root "${INPUT_ROOT:-.}")
  [ -n "${INPUT_CONFIG:-}" ] && cmd+=(--config "$INPUT_CONFIG")
  local out status
  out=$(env -u GH_TOKEN -u GITHUB_TOKEN "${cmd[@]}" 2>/dev/null)
  status=$?
  if [ "$status" -eq 0 ] && printf '%s' "$out" | jq -e 'type == "object" and (.error != true)' >/dev/null 2>&1; then
    CONFIG_BASELINES_JSON=$(printf '%s' "$out" | jq -c '.baselines // {} | if type == "object" then . else {} end')
    CONFIG_BASELINES_STATE=ok
    return 0
  fi
  # The message reaches a workflow command, so control characters go.
  CONFIG_BASELINES_ERROR=$(printf '%s' "$out" | jq -r 'select(type == "object") | .message // empty | strings' 2>/dev/null | head -1 | tr -d '\000-\037\177')
  [ -n "$CONFIG_BASELINES_ERROR" ] || CONFIG_BASELINES_ERROR="fallow config show exited ${status}"
  CONFIG_BASELINES_STATE=failed
  return 1
}

# True when the `args` input passes the flag `--<name>`, alone or with `=`.
# The analysis splits `args` on spaces and tabs, so both separate a flag.
args_have_flag() {
  grep -qE -- "[[:space:]]--${1}([[:space:]=]|\$)" <<< " ${INPUT_ARGS:-}"
}

# Print each value that the `args` input gives the flag `--<name>`, one per
# line, from `--<name> value` and `--<name>=value`. It reads the arguments
# as the CLI gets them: analyze.sh removes the path prefix options first, and
# each word after `--` is a path.
args_flag_values() {
  local name=$1 prev="" word skip=false
  local -a words=()
  read -ra words <<< "${INPUT_ARGS:-}"
  for word in ${words[@]+"${words[@]}"}; do
    if [ "$skip" = true ]; then skip=false; continue; fi
    case "$word" in
      --report-path-prefix|--annotations-path-prefix) skip=true; continue ;;
      --report-path-prefix=*|--annotations-path-prefix=*) continue ;;
      --) return 0 ;;
    esac
    [ "$prev" = "--${name}" ] && printf '%s\n' "$word"
    case "$word" in
      "--${name}="*) printf '%s\n' "${word#"--${name}="}" ;;
    esac
    prev=$word
  done
}

# Print the path that the config names for one baseline key (`deadCode`,
# `health` or `duplication`), when the run reads it. The CLI reads no config
# baseline under `--no-baseline`, or for a baseline that the run saves. A
# second argument "saves" marks that the run saves this baseline. Prints
# nothing when the config cannot be read: the run itself reports that error.
# Call load_config_baselines in the calling shell first: a command
# substitution runs this function in a subshell, which keeps no state.
config_baseline_for_run() {
  local key=$1 saves=${2:-}
  [ "$saves" = "saves" ] && return 0
  args_have_flag no-baseline && return 0
  load_config_baselines || return 0
  printf '%s' "$CONFIG_BASELINES_JSON" | jq -r --arg key "$key" '.[$key] // empty | strings'
}

# True when the run saves the baseline that `--baseline` reads.
run_saves_baseline() {
  [ -n "${INPUT_SAVE_BASELINE:-}" ] || args_have_flag save-baseline
}

# Print the analyses that the run names in an input ($2) and in the `args`
# flag `--<name>` ($1), with a comma before and after each one.
named_analyses() {
  printf ',%s,' "$({ printf '%s\n' "$2"; args_flag_values "$1"; } | tr '\n' ',')"
}

# True when a combined run runs `dead-code` or `architecture`. The two share
# the dead-code baseline, and the CLI reads it only for them.
combined_run_reads_dead_code_baseline() {
  local only skip
  only=$(named_analyses only-analyses "${INPUT_ONLY_ANALYSES:-}")
  skip=$(named_analyses skip-analyses "${INPUT_SKIP_ANALYSES:-}")
  if [[ "$only" = *[!,]* ]]; then
    [[ "$only" = *,dead-code,* || "$only" = *,architecture,* ]]
  else
    [[ "$skip" != *,dead-code,* || "$skip" != *,architecture,* ]]
  fi
}

is_dead_code_baseline_command() {
  case "${INPUT_COMMAND:-}" in
    "") combined_run_reads_dead_code_baseline || return 1 ;;
    dead-code|architecture) ;;
    *) return 1 ;;
  esac
  [ -n "${INPUT_BASELINE:-}" ] && return 0
  args_have_flag baseline && return 0
  local saves=""
  run_saves_baseline && saves=saves
  load_config_baselines || true
  [ -n "$(config_baseline_for_run deadCode "$saves")" ]
}

repo_relative_root() {
  local root="${INPUT_ROOT:-.}"
  root="${root#./}"
  root="${root%/}"
  # `./` and `.//` become empty after the strips, and name the workspace root.
  [ -n "$root" ] || root=.

  if [ "$root" = "." ]; then
    printf '.\n'
    return 0
  fi

  if [[ "$root" != /* ]]; then
    printf '%s\n' "${root%/}"
    return 0
  fi

  local workspace="${GITHUB_WORKSPACE:-}"
  local abs_root
  local abs_workspace
  [ -n "$workspace" ] || return 1
  # The stderr of `cd` is discarded because it restates the test: the `return 1`
  # is the answer, and the caller warns on it.
  abs_root=$(cd "$root" 2>/dev/null && pwd -P) || return 1
  abs_workspace=$(cd "$workspace" 2>/dev/null && pwd -P) || return 1

  if [ "$abs_root" = "$abs_workspace" ]; then
    printf '.\n'
  elif [[ "$abs_root" == "$abs_workspace/"* ]]; then
    printf '%s\n' "${abs_root#"$abs_workspace/"}"
  else
    return 1
  fi
}

normalize_config_path() {
  local path=$1
  local root="${INPUT_ROOT:-.}"

  path="${path#./}"
  root="${root#./}"

  if [[ "$path" = /* ]]; then
    local abs_root
    # The stderr of `cd` is discarded because a missing root is reported by the
    # command that needs it, not by this path normalizer.
    abs_root=$(cd "${INPUT_ROOT:-.}" 2>/dev/null && pwd -P)
    if [ -n "$abs_root" ] && [[ "$path" == "$abs_root/"* ]]; then
      path="${path#"$abs_root/"}"
    fi
  elif [ "$root" != "." ] && [[ "$path" == "$root/"* ]]; then
    path="${path#"$root/"}"
  fi

  printf '%s\n' "$path"
}

find_changed_fallow_config() {
  local changed_files_json=$1
  local explicit_config=""
  local matched=""
  local root_prefix=""

  if [ -n "${INPUT_CONFIG:-}" ]; then
    explicit_config=$(normalize_config_path "$INPUT_CONFIG")
  fi
  if [ -n "${INPUT_ROOT:-}" ] && [ "$INPUT_ROOT" != "." ]; then
    root_prefix="${INPUT_ROOT#./}/"
  fi

  matched=$(printf '%s' "$changed_files_json" | jq -r \
    --arg explicit "$explicit_config" --arg root "$root_prefix" '
    .[]
    | sub("^\\./"; "")
    | if ($root != "" and startswith($root)) then ltrimstr($root) else . end
    | select(
        . == ".fallowrc.json"
        or . == ".fallowrc.jsonc"
        or . == "fallow.toml"
        or . == ".fallow.toml"
        or ($explicit != "" and . == $explicit)
      )
  ' | head -1)

  if [ -n "$matched" ]; then
    printf '%s\n' "$matched"
    return 0
  fi

  return 1
}

# Print a changed Fallow config outside `root` that the run loads: the CLI also
# reads the config of a parent directory, and an explicit config from the
# working directory. $1 is the JSON list of changed files, relative to the
# repository.
find_changed_fallow_config_above_root() {
  local dir name
  local -a paths=()
  dir=$(repo_relative_root) || return 1
  while [ "$dir" != "." ]; do
    case "$dir" in */*) dir=${dir%/*} ;; *) dir=. ;; esac
    for name in .fallowrc.json .fallowrc.jsonc fallow.toml .fallow.toml; do
      paths+=("$dir/$name")
    done
  done
  [ -z "${INPUT_CONFIG:-}" ] || paths+=("${INPUT_CONFIG#"${GITHUB_WORKSPACE:-}"/}")
  [ "${#paths[@]}" -gt 0 ] || return 1
  printf '%s' "$1" | jq -er 'first(.[] | select(IN($ARGS.positional[] | ltrimstr("./"))))' --args "${paths[@]}"
}

# Print the JSON list of the files changed since $1, relative to the
# repository. Prints nothing when Git cannot compare the two commits.
repository_changed_files() {
  local base
  base=$(git merge-base "$1" HEAD 2>/dev/null) || base=$1
  git diff --name-only -z "$base" HEAD 2>/dev/null | jq -Rs 'split("\u0000") | map(select(length > 0))'
}

# Rewrite a repository-relative unified diff (the `gh pr diff` output) to paths
# relative to the root <prefix>, and drop each file section outside the root.
# The `git diff --relative` diffs already have this form, so every consumer
# reads one path base. Only the header lines of a section are rewritten: a
# hunk line that looks like `+++ b/...` is content.
rebase_diff_to_root() {
  local prefix=$1
  awk -v p="$prefix" '
    function strip_lead(line, lead) {
      if (index(line, lead p) == 1) {
        return lead substr(line, length(lead p) + 1)
      }
      return ""
    }
    /^diff --git / {
      in_header = 1
      keep = 0
      if (index($0, "diff --git a/" p) == 1) {
        rest = substr($0, length("diff --git a/" p) + 1)
        pos = index(rest, " b/" p)
        if (pos > 0) {
          keep = 1
          print "diff --git a/" substr(rest, 1, pos - 1) " b/" substr(rest, pos + length(" b/" p))
        }
      }
      next
    }
    !keep { next }
    /^@@/ { in_header = 0 }
    in_header {
      n = split("--- a/|+++ b/|rename from |rename to |copy from |copy to ", leads, "|")
      for (i = 1; i <= n; i++) {
        out = strip_lead($0, leads[i])
        if (out != "") { print out; next }
      }
    }
    { print }
  '
}

# Write the PR diff from the GitHub API to $1, rebased onto the root. `gh pr
# diff` returns the unified-diff format of git, with repository-relative
# paths. Returns 0 when the API call succeeded and the root is inside the
# workspace; returns 1 otherwise and leaves $1 empty.
fallow_scope_fetch_pr_diff() {
  local dest=$1 err raw root
  : > "$dest"
  [ -n "${GH_TOKEN:-}" ] && [ -n "${PR_NUMBER:-}" ] && [ -n "${GH_REPO:-}" ] || return 1
  err=$(mktemp)
  raw=$(mktemp)
  if ! gh pr diff "$PR_NUMBER" --repo "$GH_REPO" > "$raw" 2> "$err"; then
    replay_stderr_as_debug "$err" "gh pr diff"
    rm -f "$raw"
    return 1
  fi
  replay_stderr_as_debug "$err" "gh pr diff"
  root=$(repo_relative_root || true)
  if [ -z "$root" ]; then
    echo "::warning::fallow: absolute root is outside GITHUB_WORKSPACE; the GitHub PR diff cannot be scoped safely." >&2
    rm -f "$raw"
    return 1
  elif [ "$root" = "." ]; then
    if ! cp "$raw" "$dest"; then
      rm -f "$raw" "$dest"
      return 1
    fi
  else
    if ! rebase_diff_to_root "${root%/}/" < "$raw" > "$dest"; then
      rm -f "$raw" "$dest"
      return 1
    fi
  fi
  rm -f "$raw"
  return 0
}

# Resolve automatic changed-since from the event context when the user left
# INPUT_CHANGED_SINCE empty and enabled INPUT_AUTO_CHANGED_SINCE.
# Sets RESOLVED_AUTO_CHANGED_SINCE and RESOLVED_AUTO_CHANGED_SINCE_SOURCE
# ("pr", "merge_group", or "").
resolve_auto_changed_since() {
  RESOLVED_AUTO_CHANGED_SINCE=""
  RESOLVED_AUTO_CHANGED_SINCE_SOURCE=""
  [ -z "${INPUT_CHANGED_SINCE:-}" ] || return 0
  [ "${INPUT_AUTO_CHANGED_SINCE:-}" = "true" ] || return 0
  case "${EVENT_NAME:-}" in
    pull_request|pull_request_target)
      if [ -n "${PR_BASE_SHA:-}" ]; then
        RESOLVED_AUTO_CHANGED_SINCE="$PR_BASE_SHA"
        RESOLVED_AUTO_CHANGED_SINCE_SOURCE="pr"
      fi
      ;;
    merge_group)
      if [ -n "${MERGE_GROUP_BASE_SHA:-}" ]; then
        RESOLVED_AUTO_CHANGED_SINCE="$MERGE_GROUP_BASE_SHA"
        RESOLVED_AUTO_CHANGED_SINCE_SOURCE="merge_group"
      fi
      ;;
  esac
}

# Reject a changed-since ref that Git could read as an option or that carries
# ASCII control characters. Shared by scope.sh and analyze.sh.
validate_changed_since_value() {
  local value=$1
  if [[ "$value" = -* ]]; then
    printf '%s\n' "::error::changed-since must not begin with '-'"
    return 1
  fi
  if contains_ascii_control "$value"; then
    printf '%s\n' "::error::changed-since must not contain ASCII control characters"
    return 1
  fi
}

# Refuse a ref or a path that Git could read as an option, or that could add a
# line to `$GITHUB_ENV`, before the step runs Git or writes a file command.
fallow_scope_validate_inputs() {
  local changed_since="${INPUT_CHANGED_SINCE:-}"
  local diff_file=$1

  resolve_auto_changed_since
  if [ -z "$changed_since" ] && [ -n "$RESOLVED_AUTO_CHANGED_SINCE" ]; then
    changed_since="$RESOLVED_AUTO_CHANGED_SINCE"
  fi
  validate_changed_since_value "$changed_since" || return 1
  if contains_ascii_control "$diff_file"; then
    printf '%s\n' "::error::diff-file must not contain ASCII control characters"
    return 1
  fi
  if [ -n "${FALLOW_ACTION_ARTIFACTS_MANIFEST:-}" ]; then
    if ! valid_action_artifacts_manifest "$FALLOW_ACTION_ARTIFACTS_MANIFEST" \
       || [ ! -w "$FALLOW_ACTION_ARTIFACTS_MANIFEST" ]; then
      printf '%s\n' "::error::Invalid FALLOW_ACTION_ARTIFACTS_MANIFEST."
      return 1
    fi
  fi
}

# --- Make a merge base available on shallow clones ---
# `fallow --changed-since <base>` diffs against merge-base(<base>, HEAD). The
# default actions/checkout clone has depth 1, so the base commit and the merge
# base are not in the clone and the CLI exits 2 with "no merge base". Fetch the
# smallest history that gives a merge base:
#   1. The base commit itself (depth 1).
#   2. For a merge commit (the pull_request default checkout), its parents.
#      The first parent is the base branch tip, so this is usually enough.
#   3. Otherwise deepen both histories in bounded steps.
# The fetches use the checkout credentials, or none for a public fork PR. A
# failed fetch never fails the job: the changed-files cascade below still runs.
MERGE_BASE_DEEPEN_STEPS="50 100 200 400"

has_merge_base() {
  git merge-base "$1" HEAD >/dev/null 2>&1
}

fetch_for_merge_base() {
  local fetch_err
  fetch_err=$(mktemp)
  git fetch --no-tags "$@" 2> "$fetch_err" || true
  replay_stderr_as_debug "$fetch_err" "git fetch $*"
}

ensure_changed_since_merge_base() {
  local base=$1 base_sha head_sha parent_count step
  [ "$(git rev-parse --is-shallow-repository 2>/dev/null)" = "true" ] || return 0
  head_sha=$(git rev-parse --verify -q 'HEAD^{commit}') || return 0
  if ! git cat-file -e "${base}^{commit}" 2>/dev/null; then
    fetch_for_merge_base --depth=1 origin "$base"
  fi
  base_sha=$(git rev-parse --verify -q "${base}^{commit}") || return 0
  has_merge_base "$base_sha" && return 0
  # `git cat-file -p` lists every parent even when the clone grafts them away.
  parent_count=$(git cat-file -p "$head_sha" 2>/dev/null | awk '/^parent /{n++} /^$/{exit} END{print n+0}')
  if [ "${parent_count:-0}" -gt 1 ]; then
    fetch_for_merge_base --depth=2 origin "$head_sha"
    has_merge_base "$base_sha" && return 0
  fi
  for step in $MERGE_BASE_DEEPEN_STEPS; do
    fetch_for_merge_base --deepen="$step" origin "$head_sha" "$base_sha"
    has_merge_base "$base_sha" && return 0
  done
  echo "::warning::fallow: found no merge base between ${base_sha:0:7} and HEAD in this shallow clone. Use fetch-depth: 0 in actions/checkout."
}

# Resolve the scope, export it to this process and write it to $GITHUB_ENV.
# Exits 2 on invalid input, before any Git command or file-command write.
fallow_scope_main() {
  # Honor an explicit empty INPUT_DIFF_FILE (for example on a second action
  # invocation in one job) instead of inheriting a prior step's FALLOW_DIFF_FILE
  # from $GITHUB_ENV.
  local inherited_diff="${FALLOW_DIFF_FILE:-}"
  local user_diff_input="${INPUT_DIFF_FILE-${inherited_diff}}"
  local scope_dir

  fallow_scope_validate_inputs "$user_diff_input" || exit 2

  ARTIFACTS_DIR="${INPUT_ARTIFACTS_DIR:-.}"
  if [ -z "$ARTIFACTS_DIR" ]; then
    ARTIFACTS_DIR="."
  fi
  fallow_scope_validate_artifacts_dir "$ARTIFACTS_DIR" || exit 2

  scope_dir=$(fallow_scope_dir)
  if ! mkdir -p "$scope_dir"; then
    echo "::error::Failed to create the scope directory: ${scope_dir}"
    exit 2
  fi
  CHANGED_FILES_FILE="$scope_dir/changed-files.json"
  AUTO_DIFF_FILE="$scope_dir/pr.diff"
  # A self-hosted runner without RUNNER_TEMP keeps the directory between jobs.
  rm -f "$CHANGED_FILES_FILE" "$AUTO_DIFF_FILE"


  FALLOW_DIFF_FILE="$user_diff_input"
  CHANGED_FILES_UNAVAILABLE=false

  # --- Auto-detect changed-since in PR and merge_group context ---

  AUTO_CHANGED_SINCE=false
  USER_DIFF_FILE=false
  [ -n "${FALLOW_DIFF_FILE:-}" ] && USER_DIFF_FILE=true

  resolve_auto_changed_since
  if [ -n "$RESOLVED_AUTO_CHANGED_SINCE" ]; then
    INPUT_CHANGED_SINCE="$RESOLVED_AUTO_CHANGED_SINCE"
    AUTO_CHANGED_SINCE=true
    if [ "$RESOLVED_AUTO_CHANGED_SINCE_SOURCE" = "merge_group" ]; then
      echo "::notice::Fallow analyzes the files changed since the merge group base ${MERGE_GROUP_BASE_SHA:0:7}."
    else
      echo "::notice::Fallow analyzes the files changed since the PR base ${PR_BASE_SHA:0:7}."
    fi
  elif [ -z "${INPUT_CHANGED_SINCE:-}" ] && [ "${INPUT_AUTO_CHANGED_SINCE:-}" = "true" ] && \
       [ "${EVENT_NAME:-}" = "merge_group" ] && [ -z "${MERGE_GROUP_BASE_SHA:-}" ]; then
    echo "::warning::fallow: merge_group event has no base SHA; auto-changed-since could not scope this run. Pass changed-since explicitly to scope merge queue runs."
  fi

  if [ -n "${INPUT_CHANGED_SINCE:-}" ]; then
    ensure_changed_since_merge_base "$INPUT_CHANGED_SINCE"
  fi

  # --- Pre-compute changed files list for downstream filtering ---
  # Downstream steps (mutation, comment, summary, annotations, review) need the
  # list of changed files to scope results to the PR. On shallow clones (the
  # default actions/checkout depth), git diff against the base SHA fails. The
  # list is computed here once, with git first and then the GitHub API.

  _CHANGED_JSON=""
  _API_CHANGED_JSON=""

  if [ -n "${INPUT_CHANGED_SINCE:-}" ]; then
    _ROOT="${INPUT_ROOT:-.}"
    _CHANGED_JSON=""

    # Try three-dot diff (precise: changes since merge-base, needs full history)
    _SCOPE_ERR=$(mktemp)
    _CHANGED_JSON=$(cd "$_ROOT" && git diff --name-only -z --relative "${INPUT_CHANGED_SINCE}...HEAD" -- . 2> "$_SCOPE_ERR" | jq -Rs 'split("\u0000") | map(select(length > 0))') || _CHANGED_JSON=""
    replay_stderr_as_debug "$_SCOPE_ERR" "git diff --name-only"

    # Shallow clone fallback: fetch the base commit and try two-dot diff
    if [ -z "$_CHANGED_JSON" ]; then
      # The stderr of `git cat-file -e` is discarded because it is a pure
      # existence test and the fetch below is the answer to a missing commit.
      if ! git cat-file -e "${INPUT_CHANGED_SINCE}^{commit}" 2>/dev/null; then
        _FETCH_ERR=$(mktemp)
        git fetch --depth=1 origin "$INPUT_CHANGED_SINCE" 2> "$_FETCH_ERR" || true
        replay_stderr_as_debug "$_FETCH_ERR" "git fetch"
      fi
      _SCOPE_ERR=$(mktemp)
      _CHANGED_JSON=$(cd "$_ROOT" && git diff --name-only -z --relative "${INPUT_CHANGED_SINCE}" HEAD -- . 2> "$_SCOPE_ERR" | jq -Rs 'split("\u0000") | map(select(length > 0))') || _CHANGED_JSON=""
      replay_stderr_as_debug "$_SCOPE_ERR" "git diff --name-only"
    fi

    # Last resort: GitHub API (works regardless of clone depth).
    # Distinguish API failure (rate limit, 5xx, expired token, missing
    # permissions) from "no PR context" (no GH_TOKEN / PR_NUMBER / GH_REPO).
    # On API failure, set `changed_files_unavailable=true` so downstream
    # workflow steps can gate on the degraded state rather than silently
    # running unscoped analysis. The existing shallow-clone warning below
    # keeps its framing for the no-API-credentials case.
    if [ -z "$_CHANGED_JSON" ] \
        && [ -n "${GH_TOKEN:-}" ] && [ -n "${PR_NUMBER:-}" ] && [ -n "${GH_REPO:-}" ]; then
      _API_TMP=$(mktemp)
      _API_ERR=$(mktemp)
      trap 'rm -f "$_API_TMP" "$_API_ERR"' EXIT
      if gh api --paginate "repos/${GH_REPO}/pulls/${PR_NUMBER}/files" --jq '.[].filename | @json' \
           > "$_API_TMP" 2> "$_API_ERR"; then
        _CHANGED_JSON=$(jq -s '.' "$_API_TMP")
        _API_CHANGED_JSON=$_CHANGED_JSON
        if printf '%s' "$_CHANGED_JSON" | jq -e 'length > 0' >/dev/null 2>&1; then
          _API_ROOT=$(repo_relative_root || true)
          if [ -z "$_API_ROOT" ]; then
            echo "::warning::fallow: absolute root is outside GITHUB_WORKSPACE; GitHub API paths cannot be scoped safely." >&2
            CHANGED_FILES_UNAVAILABLE=true
            _CHANGED_JSON='[]'
          elif [ "$_API_ROOT" != "." ]; then
            # Strip root prefix; API returns repo-root-relative paths, fallow JSON uses root-relative.
            _CHANGED_JSON=$(printf '%s' "$_CHANGED_JSON" | jq -c --arg prefix "${_API_ROOT%/}/" \
              'map(select(startswith($prefix)) | ltrimstr($prefix))')
          fi
        fi
      else
        _STDERR_HEAD=$(head -3 "$_API_ERR" | tr '\n' ' ')
        echo "::warning::fallow: GitHub API call to list PR files failed; the summary and annotations need a changed file list and will stop with exit code 2. stderr: ${_STDERR_HEAD} Re-run the job to retry. If persistent, check 'gh auth status' and repo permissions." >&2
        CHANGED_FILES_UNAVAILABLE=true
      fi
    fi

    if [ -n "$_CHANGED_JSON" ]; then
      printf '%s\n' "$_CHANGED_JSON" > "$CHANGED_FILES_FILE"
    else
      echo "::warning::Could not determine changed files for --changed-since scoping. Use fetch-depth: 0 in actions/checkout for best results."
    fi
  fi

  # The config change is checked first, so `fallow config show` runs only when a
  # config file changed.
  CONFIG_SCOPE_TRIGGER=""
  if printf '%s' "$_CHANGED_JSON" | jq -e 'length > 0' >/dev/null 2>&1; then
    CONFIG_SCOPE_TRIGGER=$(find_changed_fallow_config "$_CHANGED_JSON" || true)
  fi
  if [ -z "$CONFIG_SCOPE_TRIGGER" ] && [ -n "${INPUT_CHANGED_SINCE:-}" ]; then
    CONFIG_SCOPE_TRIGGER=$(find_changed_fallow_config_above_root \
      "${_API_CHANGED_JSON:-$(repository_changed_files "$INPUT_CHANGED_SINCE")}" || true)
  fi
  FALLOW_SCOPE_WHOLE_PROJECT=false
  if [ -n "$CONFIG_SCOPE_TRIGGER" ] && is_dead_code_baseline_command; then
    if [ "$AUTO_CHANGED_SINCE" = "true" ]; then
      if [ "$USER_DIFF_FILE" = "true" ]; then
        echo "::warning::fallow: '${CONFIG_SCOPE_TRIGGER}' changed, so auto changed-since scoping is disabled for dead-code baseline comparison. The explicit diff file remains active and may still hide baseline drift until an unscoped run." >&2
      else
        echo "::warning::fallow: dead-code baseline comparison is running unscoped because '${CONFIG_SCOPE_TRIGGER}' changed. A Fallow config can add findings in files that this pull request does not change. The PR comment lists these findings. The inline review shows only findings on the changed lines." >&2
        FALLOW_SCOPE_WHOLE_PROJECT=true
      fi
      INPUT_CHANGED_SINCE=""
      rm -f "$CHANGED_FILES_FILE" "$AUTO_DIFF_FILE"
    else
      echo "::warning::fallow: '${CONFIG_SCOPE_TRIGGER}' changed while dead-code baseline comparison is explicitly scoped. Fallow config can change baseline membership, so baseline drift may stay hidden until an unscoped run." >&2
    fi
  fi

  # --- Pre-compute unified diff for line-level scoping ---
  # `fallow mutation`, `fallow audit` and `fallow health` consume a unified
  # diff for line-overlap matching: a changed-scope mutation run plans mutants
  # only on added lines, and the `hot-path-touched` verdict fires only when an
  # added line falls inside a hot function's body. Mirrors the changed-files
  # cascade above (three-dot diff, shallow-clone fetch fallback, GitHub API
  # last resort) so behavior is consistent across checkout depths.
  #
  # Skip when the user already supplied `inputs.diff-file`: respect their
  # choice. Skip when there is no changed-since, since there is nothing to
  # scope against.
  if [ -n "${INPUT_CHANGED_SINCE:-}" ] && [ -z "${FALLOW_DIFF_FILE:-}" ]; then
    _ROOT="${INPUT_ROOT:-.}"
    _DIFF_PATH="$AUTO_DIFF_FILE"
    _DIFF_OK=false

    # Three-dot diff (precise: changes since merge-base, needs full history).
    _DIFF_ERR=$(mktemp)
    if (cd "$_ROOT" && git diff --unified=0 --relative "${INPUT_CHANGED_SINCE}...HEAD" -- .) > "$_DIFF_PATH" 2> "$_DIFF_ERR"; then
      _DIFF_OK=true
    fi
    replay_stderr_as_debug "$_DIFF_ERR" "git diff --unified=0"

    # Shallow-clone fallback: fetch the base commit, retry two-dot diff.
    if [ "$_DIFF_OK" != "true" ]; then
      # The stderr of `git cat-file -e` is discarded because it is a pure
      # existence test and the fetch below is the answer to a missing commit.
      if ! git cat-file -e "${INPUT_CHANGED_SINCE}^{commit}" 2>/dev/null; then
        _FETCH_ERR=$(mktemp)
        git fetch --depth=1 origin "$INPUT_CHANGED_SINCE" 2> "$_FETCH_ERR" || true
        replay_stderr_as_debug "$_FETCH_ERR" "git fetch"
      fi
      _DIFF_ERR=$(mktemp)
      if (cd "$_ROOT" && git diff --unified=0 --relative "${INPUT_CHANGED_SINCE}" HEAD -- .) > "$_DIFF_PATH" 2> "$_DIFF_ERR"; then
        _DIFF_OK=true
      fi
      replay_stderr_as_debug "$_DIFF_ERR" "git diff --unified=0"
    fi

    # Last resort: GitHub API.
    if [ "$_DIFF_OK" != "true" ]; then
      if fallow_scope_fetch_pr_diff "$_DIFF_PATH"; then
        _DIFF_OK=true
      fi
    fi

    if [ -s "$_DIFF_PATH" ]; then
      FALLOW_DIFF_FILE="$_DIFF_PATH"
    elif [ "$_DIFF_OK" = "true" ]; then
      rm -f "$_DIFF_PATH"
    else
      rm -f "$_DIFF_PATH"
      # Soft-degrade: line-level filtering disabled, the runtime-coverage
      # filter falls back to file-level via `--changed-since`. Emit a
      # machine-greppable warning so dashboards can alert on it without
      # parsing free-form text.
      echo "::warning::fallow: warning [shallow-clone]: could not produce unified diff for line-level hot-path scoping. Use fetch-depth: 0 in actions/checkout for line-precision."
    fi
  fi

  # A pull request without changed-since (auto-changed-since: false) still
  # gets the PR diff, so the comment and the review keep their line filter and
  # the changed mutation scope has its lines.
  if [ -z "${INPUT_CHANGED_SINCE:-}" ] && [ -z "${FALLOW_DIFF_FILE:-}" ] && [ -n "${PR_NUMBER:-}" ]; then
    fallow_scope_fetch_pr_diff "$AUTO_DIFF_FILE" || true
    if [ -s "$AUTO_DIFF_FILE" ]; then
      FALLOW_DIFF_FILE="$AUTO_DIFF_FILE"
    else
      rm -f "$AUTO_DIFF_FILE"
    fi
  fi

  FALLOW_SCOPE_CHANGED_SINCE="${INPUT_CHANGED_SINCE:-}"
  FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE="$CHANGED_FILES_UNAVAILABLE"
  FALLOW_ARTIFACTS_DIR="$ARTIFACTS_DIR"
  export FALLOW_SCOPE_CHANGED_SINCE FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE \
    FALLOW_SCOPE_WHOLE_PROJECT FALLOW_ARTIFACTS_DIR
  if [ -n "$FALLOW_DIFF_FILE" ]; then
    export FALLOW_DIFF_FILE
  else
    unset FALLOW_DIFF_FILE
  fi
  if [ -f "$CHANGED_FILES_FILE" ]; then
    export FALLOW_CHANGED_FILES_FILE="$CHANGED_FILES_FILE"
  else
    unset FALLOW_CHANGED_FILES_FILE
  fi

  ensure_action_artifacts_manifest "$scope_dir" || exit 2

  # Later composite steps see only $GITHUB_ENV, not exported shell variables.
  if [ -n "${GITHUB_ENV:-}" ]; then
    {
      printf '%s\n' \
        "FALLOW_SCOPE_CHANGED_SINCE=${FALLOW_SCOPE_CHANGED_SINCE}" \
        "FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE=${FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE}" \
        "FALLOW_SCOPE_WHOLE_PROJECT=${FALLOW_SCOPE_WHOLE_PROJECT}" \
        "FALLOW_ARTIFACTS_DIR=${FALLOW_ARTIFACTS_DIR}"
      if [ -n "${FALLOW_DIFF_FILE:-}" ]; then
        printf '%s\n' "FALLOW_DIFF_FILE=${FALLOW_DIFF_FILE}"
      elif [ -n "${inherited_diff:-}" ]; then
        printf '%s\n' "FALLOW_DIFF_FILE="
      fi
      [ -n "${FALLOW_CHANGED_FILES_FILE:-}" ] && printf '%s\n' "FALLOW_CHANGED_FILES_FILE=${FALLOW_CHANGED_FILES_FILE}"
    } >> "$GITHUB_ENV"
  fi
  return 0
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  # Disable errexit: composite action runners inject -e via the shell
  # invocation, but this script handles errors explicitly with if-guards.
  set +e -o pipefail
  fallow_scope_main
  exit 0
fi
