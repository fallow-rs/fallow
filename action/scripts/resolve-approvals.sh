#!/usr/bin/env bash
set -euo pipefail

# Resolve scoped guardrail config-change approvals for `command: audit` from:
# - A2: `approve-config-changes` Action input (refused on pull_request events
#   if `.github/` changed or changed files are unavailable)
# - A1: `allow-pr-approvals: true` on `pull_request` events (APPROVED reviews
#   on the current PR head SHA by human collaborators with write/admin access)
#
# Writes a JSON array of structured approval entries to $1 when at least one
# approval is resolved; leaves $1 absent when there are none.

OUTPUT_FILE=${1:?output file path is required}
SCRIPT_DIR="$(dirname -- "${BASH_SOURCE[0]}")"

# shellcheck source=workflow-command.sh
source "${SCRIPT_DIR}/workflow-command.sh"

[ "${INPUT_COMMAND:-}" = audit ] || exit 0

ALLOW_PR="${INPUT_ALLOW_PR_APPROVALS:-false}"
RAW_INPUT="${INPUT_APPROVE_CONFIG_CHANGES:-}"

if [ "$ALLOW_PR" != true ] && [ -z "$RAW_INPUT" ]; then
  exit 0
fi

ALL_APPROVALS="[]"

append_json_array() {
  local extra=$1
  ALL_APPROVALS=$(jq -cn --argjson a "$ALL_APPROVALS" --argjson b "$extra" '$a + $b')
}

# Verify repository-wide changed files on pull request events so a subdirectory
# `root` or a rename out of `.github/` cannot bypass the `.github/` refusal.
# Fails closed (exit 2) when repository changed files cannot be determined.
check_repo_github_edits() {
  local repo_root="" base_ref="${PR_BASE_SHA:-${INPUT_CHANGED_SINCE:-}}"
  local paths="" api_paths="" line="" lower=""

  if repo_root=$(git -C "${INPUT_ROOT:-.}" rev-parse --show-toplevel 2>/dev/null) && [ -n "$base_ref" ]; then
    if paths=$(git -C "$repo_root" diff --name-only --no-renames "$base_ref"...HEAD 2>/dev/null); then
      while IFS= read -r line; do
        [ -n "$line" ] || continue
        lower=$(printf '%s' "$line" | tr '[:upper:]' '[:lower:]')
        case "$lower" in
          .github/*)
            echo "::error::approve-config-changes cannot run on a pull request that modifies files under .github/."
            exit 2
            ;;
        esac
      done <<< "$paths"
      return 0
    fi
  fi

  if [ -n "${GH_TOKEN:-}" ] && [ -n "${GH_REPO:-}" ] && [ -n "${PR_NUMBER:-}" ]; then
    if api_paths=$(gh api --paginate "repos/${GH_REPO}/pulls/${PR_NUMBER}/files" \
        --jq '.[] | .filename, (.previous_filename // empty)' 2>/dev/null); then
      while IFS= read -r line; do
        [ -n "$line" ] || continue
        lower=$(printf '%s' "$line" | tr '[:upper:]' '[:lower:]')
        case "$lower" in
          .github/*)
            echo "::error::approve-config-changes cannot run on a pull request that modifies files under .github/."
            exit 2
            ;;
        esac
      done <<< "$api_paths"
      return 0
    fi
  fi

  echo "::error::approve-config-changes cannot run on pull request events when repository changed files cannot be verified."
  exit 2
}

# --- A2: Action input (`approve-config-changes`) ---
if [ -n "$RAW_INPUT" ]; then
  case "${EVENT_NAME:-}" in
    pull_request|pull_request_target)
      check_repo_github_edits
      ;;
  esac

  a2_err_file=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-a2-err.XXXXXX")
  if ! A2_JSON=$(printf '%s\n' "$RAW_INPUT" | node "${SCRIPT_DIR}/parse-approvals.mjs" --source action-input 2>"$a2_err_file"); then
    a2_err=$(cat "$a2_err_file")
    rm -f -- "$a2_err_file"
    echo "::error::Invalid approve-config-changes entry: $(escape_command_data "$a2_err")"
    exit 2
  fi
  rm -f -- "$a2_err_file"
  append_json_array "$A2_JSON"
fi

# --- A1: Opt-in PR maintainer review directives (`allow-pr-approvals`) ---
if [ "$ALLOW_PR" = true ]; then
  if [ "${EVENT_NAME:-}" != pull_request ]; then
    echo "::notice::allow-pr-approvals applies only on pull_request events; skipping PR review approval lookup."
  elif [ -z "${GH_TOKEN:-}" ] || [ -z "${GH_REPO:-}" ] || [ -z "${PR_NUMBER:-}" ] || [ -z "${PR_HEAD_SHA:-}" ]; then
    echo "::warning::allow-pr-approvals requires GH_TOKEN, GH_REPO, PR_NUMBER, and PR_HEAD_SHA; skipping PR review approvals."
  else
    REVIEWS_JSON=""
    if ! REVIEWS_JSON=$(gh api --paginate "repos/${GH_REPO}/pulls/${PR_NUMBER}/reviews?per_page=100" 2>/dev/null | jq -s 'add // []'); then
      echo "::warning::Could not fetch PR reviews for allow-pr-approvals; skipping PR review approvals."
      REVIEWS_JSON=""
    fi

    if [ -n "$REVIEWS_JSON" ]; then
      # For each human reviewer (excluding PR author), find their latest
      # decisive review (APPROVED, CHANGES_REQUESTED, or DISMISSED). COMMENTED
      # reviews do not supersede APPROVED. Keep only reviewers whose latest
      # decisive review is APPROVED on the current PR head SHA and whose body
      # contains at least one `fallow-approve:` line.
      CANDIDATES=$(jq -c --arg head_sha "$PR_HEAD_SHA" --arg author "${PR_AUTHOR_LOGIN:-}" '
        map(
          select(
            (.user.type // "") == "User"
            and ((.user.login // "") | test("^[A-Za-z0-9-]+$"))
            and ((.user.login // "" | ascii_downcase) != ($author | ascii_downcase))
            and (.state == "APPROVED" or .state == "CHANGES_REQUESTED" or .state == "DISMISSED")
          )
        )
        | group_by(.user.login | ascii_downcase)
        | map(last)
        | map(
            select(
              .state == "APPROVED"
              and (.commit_id // "") == $head_sha
              and ((.body // "") | test("(^|\\r?\\n)[ \\t]*fallow-approve:"; "m"))
            )
          )
        | .[]
        | {login: .user.login, body: (.body // "")}
      ' <<< "$REVIEWS_JSON")

      while IFS= read -r candidate; do
        [ -n "$candidate" ] || continue
        login=$(jq -r '.login' <<< "$candidate")
        body=$(jq -r '.body' <<< "$candidate")

        perm=""
        if ! perm=$(gh api "repos/${GH_REPO}/collaborators/${login}/permission" --jq '.permission' 2>/dev/null); then
          echo "::warning::Could not verify repository permission for @${login}; ignoring their fallow-approve directives."
          continue
        fi
        case "$perm" in
          admin|maintain|write) ;;
          *)
            echo "::notice::Ignoring fallow-approve directive from @${login} (repository permission: ${perm})."
            continue
            ;;
        esac

        directives=$(printf '%s\n' "$body" | tr -d '\r' | sed -nE 's/^[[:space:]]*fallow-approve:[[:space:]]*(.+)$/\1/p')
        [ -n "$directives" ] || continue

        parse_err_file=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-approve-err.XXXXXX")
        if pr_json=$(printf '%s\n' "$directives" | node "${SCRIPT_DIR}/parse-approvals.mjs" --source pr-review --approver "$login" --lenient 2>"$parse_err_file"); then
          append_json_array "$pr_json"
        fi
        if [ -s "$parse_err_file" ]; then
          while IFS= read -r warn_line; do
            echo "::warning::$(escape_command_data "$warn_line")"
          done < "$parse_err_file"
        fi
        rm -f -- "$parse_err_file"
      done <<< "$CANDIDATES"
    fi
  fi
fi

COUNT=$(jq 'length' <<< "$ALL_APPROVALS")
if [ "$COUNT" -gt 0 ]; then
  printf '%s\n' "$ALL_APPROVALS" > "$OUTPUT_FILE"
fi
