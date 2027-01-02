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
     [[ "$dir" = *\\* ]] || \
     [[ "$dir" =~ ^[A-Za-z]: ]] || \
     contains_ascii_control "$dir" || \
     [[ "$dir" =~ (^|/)\.\.(/|$) ]]; then
    echo "::error::artifacts-dir must be a relative path inside the workspace, got: $(escape_command_data "$dir")"
    return 1
  fi
}

# --- config change: begin ---
# The Action and the GitLab template hold the same copy of this block.

# Reads the arguments of the analysis into RUN_* variables. Each word after
# `--` is a path. The path prefix options do not reach the analysis.
read_run_args() {
  local arg previous="" skip=false
  RUN_BASELINE="" RUN_CONFIG="" RUN_SCOPE_FLAG="" RUN_ONLY="," RUN_SKIP="," RUN_READS_CONFIG_BASELINE=true
  for arg in "$@"; do
    if [ "$skip" = true ]; then skip=false; continue; fi
    case "$arg" in
      --report-path-prefix|--annotations-path-prefix) skip=true; continue ;;
      --report-path-prefix=*|--annotations-path-prefix=*) continue ;;
    esac
    case "$previous" in
      --baseline) RUN_BASELINE=$arg ;;
      --config|-c) RUN_CONFIG=$arg ;;
      --only-analyses) RUN_ONLY="$RUN_ONLY$arg," ;;
      --skip-analyses) RUN_SKIP="$RUN_SKIP$arg," ;;
    esac
    previous=$arg
    case "$arg" in
      --) return 0 ;;
      --baseline=*) RUN_BASELINE=${arg#*=} ;;
      --config=*|-c=*) RUN_CONFIG=${arg#*=} ;;
      -c?*) RUN_CONFIG=${arg#-c} ;;
      --only-analyses=*) RUN_ONLY="$RUN_ONLY${arg#*=}," ;;
      --skip-analyses=*) RUN_SKIP="$RUN_SKIP${arg#*=}," ;;
      --no-baseline|--save-baseline|--save-baseline=*) RUN_READS_CONFIG_BASELINE=false ;;
      --changed-since|--changed-since=*|--diff-file|--diff-file=*|--diff-stdin) RUN_SCOPE_FLAG=${arg%%=*} ;;
    esac
  done
}

# Maps a path from the current working tree to its equivalent path relative to
# a temporary worktree root, without dereferencing symlinks in the path.
# Returns non-zero when an absolute path points inside the repository through a
# symlink that cannot be mapped cleanly into the temporary worktree.
worktree_path() {
  local top=$1 logical_top=$2 prefix=$3 target=$4 norm phys phys_dir
  norm="${target%/}"
  [ -n "$norm" ] || norm="/"
  case "$norm" in
    "$top") printf '.\n'; return 0 ;;
    "$top/"*) printf '%s\n' "${norm#"$top/"}"; return 0 ;;
  esac
  if [ -n "$logical_top" ]; then
    case "$norm" in
      "$logical_top") printf '.\n'; return 0 ;;
      "$logical_top/"*) printf '%s\n' "${norm#"$logical_top/"}"; return 0 ;;
    esac
  fi
  case "$norm" in
    /*)
      if [ -d "$norm" ]; then
        phys=$(cd -P -- "$norm" 2> /dev/null && pwd -P) || phys=""
      elif [ -e "$norm" ]; then
        phys_dir=$(cd -P -- "$(dirname -- "$norm")" 2> /dev/null && pwd -P) || phys_dir=""
        phys="${phys_dir:+$phys_dir/$(basename -- "$norm")}"
      else
        phys=""
      fi
      case "$phys" in
        "$top"|"$top/"*) return 1 ;;
      esac
      printf '%s\n' "$target"
      ;;
    *) printf '%s%s\n' "$prefix" "$target" ;;
  esac
}

# Prints the resolved config fingerprint for root $1 and optional explicit
# config $2. Returns 0 with the fingerprint on stdout, 3 when the installed CLI
# returns valid JSON without `config_fingerprint` (pinned older release), or
# non-zero (1) when the config cannot be resolved.
fallow_config_fingerprint() {
  local -a show=(config show --resolved --for dead-code --root "$1")
  local raw fp
  [ -z "${2:-}" ] || show+=(--config "$2")
  # The command needs no token. The analysis reports an invalid config, so the
  # message is discarded here. Force code config execution off on untrusted
  # events before running `fallow config show`.
  local code_cfg="${FALLOW_CODE_CONFIG:-}"
  case "${EVENT_NAME:-${GITHUB_EVENT_NAME:-}}" in
    ""|push|pull_request|workflow_dispatch|schedule|merge_group|dynamic) ;;
    *) code_cfg=deny ;;
  esac
  if [ -n "$code_cfg" ]; then
    raw=$(env -u GH_TOKEN -u GITHUB_TOKEN -u GITLAB_TOKEN FALLOW_CODE_CONFIG="$code_cfg" fallow "${show[@]}" 2> /dev/null) || return 1
  else
    raw=$(env -u GH_TOKEN -u GITHUB_TOKEN -u GITLAB_TOKEN fallow "${show[@]}" 2> /dev/null) || return 1
  fi
  if fp=$(printf '%s\n' "$raw" | jq -er '.config_fingerprint | strings | select(length > 0)' 2> /dev/null); then
    printf '%s\n' "$fp"
    return 0
  fi
  if printf '%s\n' "$raw" | jq -e 'type == "object" and (has("config_fingerprint") | not)' > /dev/null 2>&1; then
    return 3
  fi
  return 1
}

# Compatibility fallback for pinned older Fallow releases that do not emit
# `config_fingerprint` in `config show --resolved`.
legacy_changed_fallow_config() {
  local base=$1 top=$2 logical_top=$3 prefix=$4 explicit=${5:-} api_json=${6:-} rel_cfg="" files="" f
  if [ -n "$explicit" ]; then
    rel_cfg=$(worktree_path "$top" "$logical_top" "$prefix" "$explicit") || {
      printf '%s\n' "the resolved Fallow config changed"
      return 0
    }
    rel_cfg="${rel_cfg#./}"
  fi
  if [ -n "$api_json" ] && [ -f "$api_json" ]; then
    files=$(jq -r '.[] | strings' "$api_json" 2> /dev/null) || files=""
  else
    files=$(git diff --name-only "$base" HEAD 2> /dev/null) || {
      printf '%s\n' "the resolved Fallow config changed"
      return 0
    }
  fi
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    if [ -n "$rel_cfg" ] && [ "$f" = "$rel_cfg" ]; then
      printf '%s\n' "'$f' changed"
      return 0
    fi
    case "$(basename -- "$f")" in
      .fallowrc|.fallowrc.json|.fallowrc.jsonc|fallow.toml|.fallow.toml)
        printf '%s\n' "'$f' changed"
        return 0
        ;;
    esac
  done <<< "$files"
}

# Compares the complete resolved Fallow config of HEAD and base $1 for root $2
# and optional explicit config $3. Prints a reason phrase when the configs
# differ or cannot be compared so the caller analyzes the whole project; prints
# nothing when both resolve to the same config fingerprint.
changed_fallow_config() {
  local base top logical_top="" prefix prefix_trimmed head_fp head_rc=0 base_fp wt base_root base_config=""
  base=$(git merge-base "$1" HEAD 2> /dev/null) || base=$1
  if ! git cat-file -e "$base^{commit}" 2> /dev/null; then
    printf '%s\n' "the base commit is unavailable to compare the Fallow config"
    return 0
  fi
  top=$(git rev-parse --show-toplevel 2> /dev/null) || {
    printf '%s\n' "the resolved Fallow config changed"
    return 0
  }
  prefix=$(git rev-parse --show-prefix 2> /dev/null)
  prefix_trimmed="${prefix%/}"
  if [ -z "$prefix_trimmed" ]; then
    logical_top="${PWD%/}"
  elif [ "${PWD%"/$prefix_trimmed"}" != "$PWD" ]; then
    logical_top="${PWD%"/$prefix_trimmed"}"
  fi
  head_fp=$(fallow_config_fingerprint "$2" "$3") || head_rc=$?
  if [ "$head_rc" -eq 3 ]; then
    legacy_changed_fallow_config "$base" "$top" "$logical_top" "$prefix" "$3" "${4:-}"
    return 0
  fi
  if [ "$head_rc" -ne 0 ]; then
    printf '%s\n' "the resolved Fallow config changed"
    return 0
  fi
  base_root=$(worktree_path "$top" "$logical_top" "$prefix" "$2") || {
    printf '%s\n' "the resolved Fallow config changed"
    return 0
  }
  if [ -n "$3" ]; then
    base_config=$(worktree_path "$top" "$logical_top" "$prefix" "$3") || {
      printf '%s\n' "the resolved Fallow config changed"
      return 0
    }
  fi
  wt=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-base-wt.XXXXXXXX" 2> /dev/null) || {
    printf '%s\n' "the resolved Fallow config changed"
    return 0
  }
  base_fp=$(
    trap 'git -c core.hooksPath=/dev/null worktree remove --force "$wt" 2> /dev/null || rm -rf "$wt"; git worktree prune 2> /dev/null || true' EXIT
    GIT_LFS_SKIP_SMUDGE=1 git -c core.hooksPath=/dev/null worktree add --detach --quiet "$wt" "$base" 2> /dev/null || exit 1
    cd "$wt" && fallow_config_fingerprint "$base_root" "$base_config"
  ) || base_fp=""
  if [ -z "$base_fp" ] || [ "$head_fp" != "$base_fp" ]; then
    printf '%s\n' "the resolved Fallow config changed"
  fi
}

# True when command $1 compares a dead-code baseline. $2 is the baseline of the
# job, $3 is the root and $4 is the explicit config. Call read_run_args first.
# A combined run reads this baseline only for dead-code and architecture.
compares_dead_code_baseline() {
  case "$1" in
    dead-code|architecture) ;;
    "")
      if [[ "$RUN_ONLY" = *[!,]* ]]; then
        [[ "$RUN_ONLY" = *,dead-code,* || "$RUN_ONLY" = *,architecture,* ]] || return 1
      elif [[ "$RUN_SKIP" = *,dead-code,* && "$RUN_SKIP" = *,architecture,* ]]; then
        return 1
      fi
      ;;
    *) return 1 ;;
  esac
  [ -z "$2$RUN_BASELINE" ] || return 0
  [ "$RUN_READS_CONFIG_BASELINE" = true ] || return 1
  local -a show=(config show --root "$3")
  [ -z "$4" ] || show+=(--config "$4")
  # The command needs no token. The analysis reports an invalid config, so the
  # message is discarded here. Force code config execution off on untrusted
  # events before running `fallow config show`.
  local code_cfg="${FALLOW_CODE_CONFIG:-}"
  case "${EVENT_NAME:-${GITHUB_EVENT_NAME:-}}" in
    ""|push|pull_request|workflow_dispatch|schedule|merge_group|dynamic) ;;
    *) code_cfg=deny ;;
  esac
  if [ -n "$code_cfg" ]; then
    env -u GH_TOKEN -u GITHUB_TOKEN -u GITLAB_TOKEN FALLOW_CODE_CONFIG="$code_cfg" fallow "${show[@]}" 2> /dev/null \
      | jq -e '.baselines.deadCode | strings | length > 0' > /dev/null 2>&1
  else
    env -u GH_TOKEN -u GITHUB_TOKEN -u GITLAB_TOKEN fallow "${show[@]}" 2> /dev/null \
      | jq -e '.baselines.deadCode | strings | length > 0' > /dev/null 2>&1
  fi
}
# --- config change: end ---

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

# Print value $1 in the C-quoted form that git uses inside a quoted diff path.
git_quote_path() {
  printf '%s' "$1" | od -An -v -to1 | awk '
    BEGIN {
      split("007 a 010 b 011 t 012 n 013 v 014 f 015 r 042 \" 134 \\", pairs, " ")
      for (i = 1; i in pairs; i += 2) short[pairs[i]] = "\\" pairs[i + 1]
    }
    {
      for (i = 1; i <= NF; i++) {
        code = substr($i, 1, 1) * 64 + substr($i, 2, 1) * 8 + substr($i, 3, 1)
        if ($i in short) printf "%s", short[$i]
        else if (code < 32 || code > 126) printf "\\%s", $i
        else printf "%c", code
      }
    }
  '
}

# Rewrite a repository-relative unified diff (the `gh pr diff` output) to paths
# relative to the root <prefix>, and drop each file section whose new path is
# outside the root. The `git diff --relative` diffs already have this form, so
# every consumer reads one path base. A changed file that a rename moves into
# the root stays without its rename lines. A consumer would read that old path
# relative to the root and could compare with an unrelated file. A move into the
# root without a content change has no changed line, so it is dropped. Only the
# header lines of a section are rewritten: a hunk line that looks like
# `+++ b/...` is content. Git puts a path with a special character in quotes, so
# each path can be plain or C-quoted.
rebase_diff_to_root() {
  # ENVIRON keeps a backslash, and `awk -v` reads it as an escape.
  FALLOW_DIFF_PREFIX="$1" FALLOW_DIFF_QUOTED_PREFIX="$(git_quote_path "$1")" awk '
    BEGIN {
      p = ENVIRON["FALLOW_DIFF_PREFIX"]
      qp = ENVIRON["FALLOW_DIFF_QUOTED_PREFIX"]
      n = split("--- |+++ |rename from |rename to |copy from |copy to ", leads, "|")
      split("a/|b/||||", sides, "|")
    }
    # The path token without the root after its side (`a/`, `b/` or none), or
    # an empty string when the path is outside the root.
    function strip_root(token, side) {
      if (index(token, side p) == 1) return side substr(token, length(side p) + 1)
      if (index(token, "\"" side qp) == 1) return "\"" side substr(token, length("\"" side qp) + 1)
      return ""
    }
    function with_side(name, side) {
      return substr(name, 1, 1) == "\"" ? "\"" side substr(name, 2) : side name
    }
    # Sets old_token and new_token from the extended header lines of a rename or
    # a copy. Without them, both names are equal, so the two halves are too.
    function read_names(    rest, half, i) {
      old_token = ""; new_token = ""
      for (i = 2; i <= count; i++) {
        if (header[i] ~ /^(rename|copy) from /) {
          old_token = header[i]; sub(/^(rename|copy) from /, "", old_token)
          old_token = with_side(old_token, "a/")
        } else if (header[i] ~ /^(rename|copy) to /) {
          new_token = header[i]; sub(/^(rename|copy) to /, "", new_token)
          new_token = with_side(new_token, "b/")
        }
      }
      if (old_token != "" && new_token != "") return
      rest = substr(header[1], length("diff --git ") + 1)
      half = (length(rest) - 1) / 2
      old_token = substr(rest, 1, half)
      new_token = substr(rest, half + 2)
    }
    function flush_header(has_content,    i, j, line, out, new_path, from_outside) {
      if (count == 0) return
      read_names()
      new_path = strip_root(new_token, "b/")
      out = strip_root(old_token, "a/")
      from_outside = (out == "")
      for (i = 2; i <= count; i++) if (header[i] ~ /^(--- |Binary files )/) has_content = 1
      keep = (new_path != "" && (has_content || !from_outside))
      if (keep) {
        print "diff --git " (out != "" ? out : old_token) " " new_path
        for (i = 2; i <= count; i++) {
          line = header[i]
          if (from_outside && line ~ /^(similarity index|dissimilarity index|rename from|rename to|copy from|copy to) /) continue
          for (j = 1; j <= n; j++) {
            if (index(line, leads[j]) != 1) continue
            out = strip_root(substr(line, length(leads[j]) + 1), sides[j])
            if (out != "") line = leads[j] out
            break
          }
          print line
        }
      }
      count = 0
    }
    /^diff --git / {
      flush_header(0)
      in_header = 1
      count = 1
      header[1] = $0
      next
    }
    in_header && (/^@@/ || /^GIT binary patch/) {
      flush_header(1)
      in_header = 0
    }
    in_header { header[++count] = $0; next }
    keep { print }
    END { flush_header(0) }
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

# Removes the automatic scope of the analysis when the change contains the
# Fallow config of the run and the run compares a dead-code baseline. A scope
# that the user set stays, with a warning. Reads and writes the variables of
# fallow_scope_main.
fallow_scope_check_config_change() {
  local root="${INPUT_ROOT:-.}" config changed_config limit
  local -a words=()
  if [ -n "${INPUT_ARGS:-}" ]; then
    read -ra words <<< "${INPUT_ARGS//[$'\r\n']/ }"
  fi
  read_run_args --only-analyses "${INPUT_ONLY_ANALYSES:-}" --skip-analyses "${INPUT_SKIP_ANALYSES:-}" \
    ${INPUT_SAVE_BASELINE:+--save-baseline} ${words[@]+"${words[@]}"}
  config="${INPUT_CONFIG:-$RUN_CONFIG}"
  compares_dead_code_baseline "${INPUT_COMMAND:-}" "${INPUT_BASELINE:-}" "$root" "$config" || return 0
  changed_config=$(changed_fallow_config "$INPUT_CHANGED_SINCE" "$root" "$config" "$_API_CHANGED_JSON")
  [ -n "$changed_config" ] || return 0

  limit=$RUN_SCOPE_FLAG
  [ "$USER_DIFF_FILE" = "true" ] && limit=diff-file
  if [ "$AUTO_CHANGED_SINCE" = "true" ]; then
    INPUT_CHANGED_SINCE=""
    rm -f "$CHANGED_FILES_FILE"
  else
    limit="changed-since"
  fi
  changed_config=$(escape_command_data "$changed_config")
  if [ -n "$limit" ]; then
    echo "::warning::fallow: ${changed_config}, but ${limit} limits the comparison with the dead-code baseline. A Fallow config can add findings in other files, and this run does not report them." >&2
    return 0
  fi
  FALLOW_SCOPE_WHOLE_PROJECT=true
  # An empty diff keeps the review filter when the pull request changes no file
  # under the root.
  if [ -z "${FALLOW_DIFF_FILE:-}" ] && [ "${_DIFF_OK:-}" = "true" ]; then
    : > "$AUTO_DIFF_FILE"
    FALLOW_DIFF_FILE="$AUTO_DIFF_FILE"
  fi
  echo "::warning::fallow: The analysis is not limited to the changed files, because ${changed_config} and the run compares a dead-code baseline. A Fallow config can add findings in files that this pull request does not change. The PR comment lists these findings. The inline review shows only findings on the changed lines." >&2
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
    echo "::error::Failed to create the scope directory: $(escape_command_data "$scope_dir")"
    exit 2
  fi
  CHANGED_FILES_FILE="$scope_dir/changed-files.json"
  AUTO_DIFF_FILE="$scope_dir/pr.diff"
  API_CHANGED_FILES_FILE="$scope_dir/api-changed-files.json"
  # A self-hosted runner without RUNNER_TEMP keeps the directory between jobs.
  rm -f "$CHANGED_FILES_FILE" "$AUTO_DIFF_FILE" "$API_CHANGED_FILES_FILE"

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
  # The file with the changed paths of the GitHub API, or empty when Git made
  # the list. legacy_changed_fallow_config reads the list from a file.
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
      _API_TMP=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-api.XXXXXX")
      _API_ERR=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-api.XXXXXX")
      if gh api --paginate "repos/${GH_REPO}/pulls/${PR_NUMBER}/files" --jq '.[] | [.filename, .previous_filename // empty] | @json' \
           > "$_API_TMP" 2> "$_API_ERR"; then
        # Each line has the name and, for a renamed file, the old name.
        _CHANGED_JSON=$(jq -s 'map(.[0])' "$_API_TMP")
        if jq -s 'add // []' "$_API_TMP" > "$API_CHANGED_FILES_FILE"; then
          _API_CHANGED_JSON="$API_CHANGED_FILES_FILE"
        fi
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
        echo "::warning::fallow: GitHub API call to list PR files failed; the summary and annotations need a changed file list and will stop with exit code 2. stderr: $(escape_command_data "$_STDERR_HEAD") Re-run the job to retry. If persistent, check 'gh auth status' and repo permissions." >&2
        CHANGED_FILES_UNAVAILABLE=true
      fi
      rm -f "$_API_TMP" "$_API_ERR"
    fi

    if [ -n "$_CHANGED_JSON" ]; then
      printf '%s\n' "$_CHANGED_JSON" > "$CHANGED_FILES_FILE"
    else
      echo "::warning::Could not determine changed files for --changed-since scoping. Use fetch-depth: 0 in actions/checkout for best results."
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

  # --- Config change with a dead-code baseline ---
  # A Fallow config can add findings in files that the pull request does not
  # change. The automatic scope hides them, so the analysis then covers the
  # whole project. The mutation run and the review still use the diff.
  FALLOW_SCOPE_WHOLE_PROJECT=false
  if [ -n "${INPUT_CHANGED_SINCE:-}" ]; then
    fallow_scope_check_config_change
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
