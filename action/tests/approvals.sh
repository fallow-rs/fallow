#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ACTION_SCRIPTS="$(cd "${SCRIPT_DIR}/../scripts" && pwd)"

PASS=0
FAIL=0
TMP_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/fallow-action-approvals-test.XXXXXX")
trap 'rm -rf -- "$TMP_ROOT"' EXIT

assert_eq() {
  local label=$1 expected=$2 actual=$3
  if [ "$expected" = "$actual" ]; then
    PASS=$((PASS + 1))
  else
    printf 'FAIL [%s]: expected %q, got %q\n' "$label" "$expected" "$actual" >&2
    FAIL=$((FAIL + 1))
  fi
}

assert_contains() {
  local label=$1 needle=$2 haystack=$3
  if [[ "$haystack" == *"$needle"* ]]; then
    PASS=$((PASS + 1))
  else
    printf 'FAIL [%s]: expected output to contain %q\nActual:\n%s\n' "$label" "$needle" "$haystack" >&2
    FAIL=$((FAIL + 1))
  fi
}

# --- 1. check-inputs.sh command and args guards ---
out=$(INPUT_COMMAND=dead-code INPUT_ALLOW_PR_APPROVALS=true bash "${ACTION_SCRIPTS}/check-inputs.sh" 2>&1 || true)
assert_contains "reject allow-pr-approvals on non-audit" "does not accept allow-pr-approvals" "$out"

out=$(INPUT_COMMAND=dead-code INPUT_APPROVE_CONFIG_CHANGES=".fallowrc.json css-token-drift warn->off -- ok" bash "${ACTION_SCRIPTS}/check-inputs.sh" 2>&1 || true)
assert_contains "reject approve-config-changes on non-audit" "does not accept approve-config-changes" "$out"

out=$(INPUT_COMMAND=audit INPUT_ARGS="--approve-config-change '.fallowrc.json css-token-drift warn->off -- ok'" bash "${ACTION_SCRIPTS}/check-inputs.sh" 2>&1 || true)
assert_contains "reject --approve-config-change in args" "cannot contain config-change approval flags" "$out"

out=$(INPUT_COMMAND=audit INPUT_ARGS="--approve-config-change-file=/tmp/x.json" bash "${ACTION_SCRIPTS}/check-inputs.sh" 2>&1 || true)
assert_contains "reject --approve-config-change-file in args" "cannot contain config-change approval flags" "$out"

# --- 2. A2: approve-config-changes refuses .github/ edits even from subdirectory root and on renames ---
REPO_GH="${TMP_ROOT}/repo-gh"
mkdir -p "${REPO_GH}/.github/workflows" "${REPO_GH}/packages/app"
git -C "$REPO_GH" init -b main >/dev/null 2>&1
git -C "$REPO_GH" config user.email test@example.com
git -C "$REPO_GH" config user.name Test
printf 'name: ci\n' > "${REPO_GH}/.github/workflows/ci.yml"
printf '{}\n' > "${REPO_GH}/packages/app/.fallowrc.json"
git -C "$REPO_GH" add -A
git -C "$REPO_GH" commit -m base --no-gpg-sign --no-verify >/dev/null 2>&1
BASE_SHA=$(git -C "$REPO_GH" rev-parse HEAD)

# Edit .github/workflows/ci.yml and packages/app/.fallowrc.json; run from subdirectory root.
printf 'name: ci\n# edited\n' > "${REPO_GH}/.github/workflows/ci.yml"
printf '{"rules":{}}\n' > "${REPO_GH}/packages/app/.fallowrc.json"
git -C "$REPO_GH" add -A
git -C "$REPO_GH" commit -m edit-gh --no-gpg-sign --no-verify >/dev/null 2>&1

OUT_A2_GH="${TMP_ROOT}/a2-gh.json"
set +e
err=$(INPUT_COMMAND=audit EVENT_NAME=pull_request \
  INPUT_ROOT="${REPO_GH}/packages/app" \
  PR_BASE_SHA="$BASE_SHA" \
  INPUT_APPROVE_CONFIG_CHANGES=".fallowrc.json css-token-drift warn->off -- ok" \
  bash "${ACTION_SCRIPTS}/resolve-approvals.sh" "$OUT_A2_GH" 2>&1)
rc=$?
set -e
assert_eq "A2 refuses .github/ edit from subdirectory root" "2" "$rc"
assert_contains "A2 refuses .github/ edit message" "modifies files under .github/" "$err"

# Rename .github/workflows/ci.yml out of .github/ is also caught (--no-renames).
git -C "$REPO_GH" checkout -q "$BASE_SHA"
git -C "$REPO_GH" mv .github/workflows/ci.yml moved-ci.yml
git -C "$REPO_GH" commit -m rename-gh --no-gpg-sign --no-verify >/dev/null 2>&1
set +e
err=$(INPUT_COMMAND=audit EVENT_NAME=pull_request \
  INPUT_ROOT="${REPO_GH}/packages/app" \
  PR_BASE_SHA="$BASE_SHA" \
  INPUT_APPROVE_CONFIG_CHANGES=".fallowrc.json css-token-drift warn->off -- ok" \
  bash "${ACTION_SCRIPTS}/resolve-approvals.sh" "$OUT_A2_GH" 2>&1)
rc=$?
set -e
assert_eq "A2 refuses rename out of .github/" "2" "$rc"

# --- 3. A2: valid multiline input with comments + shell metacharacters in reason ---
git -C "$REPO_GH" checkout -q "$BASE_SHA"
printf '{"rules":{"css-token-drift":"off"}}\n' > "${REPO_GH}/packages/app/.fallowrc.json"
git -C "$REPO_GH" add -A
git -C "$REPO_GH" commit -m config-only --no-gpg-sign --no-verify >/dev/null 2>&1
OUT_A2_OK="${TMP_ROOT}/a2-ok.json"
# shellcheck disable=SC2016
REASON_INPUT=$'# comment line\n.fallowrc.json css-token-drift warn->off -- noisy $(echo pwned) `id` tokens\n'
INPUT_COMMAND=audit EVENT_NAME=pull_request \
  INPUT_ROOT="${REPO_GH}/packages/app" \
  PR_BASE_SHA="$BASE_SHA" \
  INPUT_APPROVE_CONFIG_CHANGES="$REASON_INPUT" \
  bash "${ACTION_SCRIPTS}/resolve-approvals.sh" "$OUT_A2_OK"
assert_eq "A2 count" "1" "$(jq 'length' "$OUT_A2_OK")"
assert_eq "A2 source" "action-input" "$(jq -r '.[0].source' "$OUT_A2_OK")"
assert_eq "A2 reason preserved literally" 'noisy $(echo pwned) `id` tokens' "$(jq -r '.[0].reason' "$OUT_A2_OK")"

# --- 4. A2: malformed entry fails closed with exit 2 ---
OUT_A2_BAD="${TMP_ROOT}/a2-bad.json"
set +e
err=$(INPUT_COMMAND=audit EVENT_NAME=workflow_dispatch \
  INPUT_APPROVE_CONFIG_CHANGES=".fallowrc.jsonc css-token-drift warn->off" \
  bash "${ACTION_SCRIPTS}/resolve-approvals.sh" "$OUT_A2_BAD" 2>&1)
rc=$?
set -e
assert_eq "A2 malformed exit code" "2" "$rc"
assert_contains "A2 malformed error" "Invalid approve-config-changes entry" "$err"

# --- 5. A1: PR review verification (permissions, SHA binding, decisive state, bot/author exclusion) ---
STUB_BIN="${TMP_ROOT}/bin"
mkdir -p "$STUB_BIN"
cat > "${STUB_BIN}/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
# Shift past `api` and optional `--paginate`
shift
if [ "${1:-}" = "--paginate" ]; then shift; fi
endpoint="${1:-}"
case "$endpoint" in
  repos/acme/app/pulls/42/reviews*)
    cat <<'JSON'
[
  {
    "id": 1,
    "user": {"login": "alice", "type": "User"},
    "state": "APPROVED",
    "commit_id": "headsha123",
    "body": "LGTM\nfallow-approve: .fallowrc.jsonc css-* warn->off -- bad wildcard skipped\nfallow-approve: .fallowrc.jsonc boundary-violation error->warn -- policy rule skipped\nfallow-approve: .fallowrc.jsonc css-token-drift warn->off -- approved by maintainer"
  },
  {
    "id": 2,
    "user": {"login": "alice", "type": "User"},
    "state": "COMMENTED",
    "commit_id": "headsha123",
    "body": "just a follow-up note"
  },
  {
    "id": 3,
    "user": {"login": "bob", "type": "User"},
    "state": "APPROVED",
    "commit_id": "headsha123",
    "body": "fallow-approve: .fallowrc.jsonc health.maxFileLines 300->500 -- later revoked"
  },
  {
    "id": 4,
    "user": {"login": "bob", "type": "User"},
    "state": "CHANGES_REQUESTED",
    "commit_id": "headsha123",
    "body": "actually hold on"
  },
  {
    "id": 5,
    "user": {"login": "stale-maintainer", "type": "User"},
    "state": "APPROVED",
    "commit_id": "oldsha000",
    "body": "fallow-approve: .fallowrc.jsonc duplication.minTokens 50->80 -- stale commit"
  },
  {
    "id": 6,
    "user": {"login": "outsider", "type": "User"},
    "state": "APPROVED",
    "commit_id": "headsha123",
    "body": "fallow-approve: .fallowrc.jsonc ignorePatterns +dist/** -- no write perm"
  },
  {
    "id": 7,
    "user": {"login": "ci-bot", "type": "Bot"},
    "state": "APPROVED",
    "commit_id": "headsha123",
    "body": "fallow-approve: .fallowrc.jsonc ignorePatterns +build/** -- bot cannot approve"
  },
  {
    "id": 8,
    "user": {"login": "prauthor", "type": "User"},
    "state": "APPROVED",
    "commit_id": "headsha123",
    "body": "fallow-approve: .fallowrc.jsonc ignorePatterns +self/** -- self approve blocked"
  }
]
JSON
    ;;
  repos/acme/app/collaborators/alice/permission)
    echo "write"
    ;;
  repos/acme/app/collaborators/outsider/permission)
    echo "read"
    ;;
  *)
    echo "unexpected gh api call: $endpoint" >&2
    exit 1
    ;;
esac
STUB
chmod +x "${STUB_BIN}/gh"

OUT_A1="${TMP_ROOT}/a1.json"
PATH="${STUB_BIN}:${PATH}" \
  INPUT_COMMAND=audit \
  INPUT_ALLOW_PR_APPROVALS=true \
  EVENT_NAME=pull_request \
  GH_TOKEN=test-token \
  GH_REPO=acme/app \
  PR_NUMBER=42 \
  PR_HEAD_SHA=headsha123 \
  PR_AUTHOR_LOGIN=prauthor \
  bash "${ACTION_SCRIPTS}/resolve-approvals.sh" "$OUT_A1"

assert_eq "A1 accepts only alice's approval" "1" "$(jq 'length' "$OUT_A1")"
assert_eq "A1 approver is alice" "alice" "$(jq -r '.[0].approver' "$OUT_A1")"
assert_eq "A1 source is pr-review" "pr-review" "$(jq -r '.[0].source' "$OUT_A1")"
assert_eq "A1 key is css-token-drift" "css-token-drift" "$(jq -r '.[0].key' "$OUT_A1")"

echo "approvals.sh: ${PASS} passed, ${FAIL} failed"
[ "$FAIL" -eq 0 ]
