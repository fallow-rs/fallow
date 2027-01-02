#!/usr/bin/env bash
# Tests of the Action change-scope step (action/scripts/scope.sh) and of the
# way analyze.sh consumes its env. action/tests/run.sh sources this file, so it
# uses the pass, fail and assert helpers and the DIR variable of run.sh.

echo ""
echo "=== Change scope step ==="

case $- in
  *e*) SC_ERREXIT=1 ;;
  *) SC_ERREXIT=0 ;;
esac
set +e

SC_SCRIPTS="$DIR/../scripts"
SC_TMP=$(mktemp -d)
SC_BIN="$SC_TMP/bin"
mkdir -p "$SC_BIN"

cat > "$SC_BIN/fallow" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "config" ]; then
  if [[ " $* " == *" --resolved "* ]]; then
    root="." cfg=""
    shift
    while [ $# -gt 0 ]; do
      case "$1" in
        --root) root=$2; shift 2 ;;
        --config) cfg=$2; shift 2 ;;
        *) shift ;;
      esac
    done
    target=""
    if [ -n "$cfg" ]; then
      target="$cfg"
    else
      dir=$(cd -P -- "$root" 2>/dev/null && pwd -P)
      while [ -n "$dir" ]; do
        for name in .fallowrc.json .fallowrc.jsonc fallow.toml .fallow.toml; do
          if [ -f "$dir/$name" ]; then target="$dir/$name"; break 2; fi
        done
        [ -e "$dir/.git" ] && break
        parent=$(dirname -- "$dir")
        [ "$parent" = "$dir" ] && break
        dir=$parent
      done
    fi
    if [ -n "$target" ] && [ -f "$target" ]; then
      fp=$(cksum < "$target" | awk '{print $1 ":" $2}')
    elif [ -n "$cfg" ]; then
      exit 2
    else
      fp="default"
    fi
    printf '{"config_fingerprint":"%s"}\n' "$fp"
    exit 0
  fi
  printf '%s\n' "${MOCK_CONFIG_JSON:-{\}}"
  exit 0
fi
printf "%s\n" "$*" >>mock-args
printf 'diff=%s\n' "${FALLOW_DIFF_FILE:-}" > mock-diff
case "$*" in
  *"--help"*) printf '%s\n' 'Usage: fallow dead-code --sarif-file <PATH>' ;;
  *) printf '%s\n' '{"protocol_version":1,"exit_code":0,"summary":{"total_findings":0}}' ;;
esac
SH
chmod +x "$SC_BIN/fallow"

# A fake `git` for the cascade cases. FAKE_GIT_FAIL_DIFF=1 makes every diff
# fail, so the scope step reaches the GitHub API fallbacks.
mkdir -p "$SC_TMP/fakegit"
cat > "$SC_TMP/fakegit/git" <<'SH'
#!/usr/bin/env bash
[ -n "${FAKE_GIT_LOG:-}" ] && printf '%s\n' "$*" >> "$FAKE_GIT_LOG"
case "$1" in
  diff)
    [ "${FAKE_GIT_FAIL_DIFF:-0}" = "1" ] && { echo "fatal: bad revision" >&2; exit 128; }
    shift
    name_only=false
    nul_delimited=false
    for arg in "$@"; do
      if [ "$arg" = "--name-only" ]; then
        name_only=true
      elif [ "$arg" = "-z" ]; then
        nul_delimited=true
      fi
    done
    if [ "$name_only" = "true" ]; then
      if [ "$nul_delimited" = "true" ]; then
        printf '%s\0' "${FAKE_CHANGED_FILES:-src/a.ts}"
      else
        printf '%s\n' "${FAKE_CHANGED_FILES:-src/a.ts}"
      fi
      exit 0
    fi
    printf '%s\n' 'diff --git a/src/a.ts b/src/a.ts'
    printf '%s\n' '--- a/src/a.ts'
    printf '%s\n' '+++ b/src/a.ts'
    printf '%s\n' '@@ -0,0 +1 @@'
    printf '%s\n' '+export const a = 1;'
    ;;
  *) exit 0 ;;
esac
SH
chmod +x "$SC_TMP/fakegit/git"

sc_git() {
  env -u GIT_DIR -u GIT_INDEX_FILE -u GIT_WORK_TREE \
    git -c user.email=test@example.com -c user.name=test -c commit.gpgsign=false \
      -c core.hooksPath=/dev/null "$@"
}

# Write a `gh` stub to <path>. It applies the `--jq` filter of the caller to
# <response>, which has the format of the pull request files API.
sc_api_stub() {
  mkdir -p "$(dirname -- "$1")"
  printf '%s' "$2" > "$1.json"
  cat > "$1" <<'SH'
#!/usr/bin/env bash
[ "${1:-}" = "api" ] || exit 0
case " $* " in
  *" --paginate "*) ;;
  *) echo "missing --paginate" >&2; exit 2 ;;
esac
while [ "$1" != "--jq" ]; do shift; done
exec jq -r "$2" "$0.json"
SH
  chmod +x "$1"
}

# Run scope.sh in <work> like the scope step: RUNNER_TEMP, GITHUB_ENV and
# GITHUB_OUTPUT are files next to <work>. Extra arguments are env assignments.
sc_run_scope() {
  local work=$1
  shift
  mkdir -p "$work.runner"
  (
    cd "$work" || exit 1
    env -u GIT_DIR -u GIT_INDEX_FILE -u GIT_WORK_TREE -u FALLOW_ACTION_ARTIFACTS_MANIFEST \
      PATH="$SC_BIN:$PATH" \
      RUNNER_TEMP="$work.runner" \
      GITHUB_ENV="$work.env" \
      GITHUB_OUTPUT="$work.scope-output" \
      "$@" bash "$SC_SCRIPTS/scope.sh"
  ) 2>&1
}

# Run analyze.sh in <work> like the analyze step after the scope step: the
# values of GITHUB_ENV come first, and the step env (the extra arguments)
# overrides them, as on a runner.
sc_run_analyze() {
  local work=$1
  shift
  local -a env_lines=()
  local line
  if [ -f "$work.env" ]; then
    while IFS= read -r line; do
      env_lines+=("$line")
    done < "$work.env"
  fi
  (
    cd "$work" || exit 1
    env -u GIT_DIR -u GIT_INDEX_FILE -u GIT_WORK_TREE -u FALLOW_ACTION_ARTIFACTS_MANIFEST \
      PATH="$SC_BIN:$PATH" \
      RUNNER_TEMP="$work.runner" \
      ${env_lines[@]+"${env_lines[@]}"} \
      GITHUB_ENV="$work.env" \
      GITHUB_OUTPUT="$work.output" \
      "$@" bash "$SC_SCRIPTS/analyze.sh"
  ) 2>&1
}

assert_eq_sc() {
  local actual="$1" expected="$2" name="$3"
  if [ "$actual" = "$expected" ]; then
    pass "$name"
  else
    fail "$name" "expected '$expected', got '$actual'"
  fi
}

sc_env_value() {
  local file=$1 key=$2
  grep "^${key}=" "$file" 2>/dev/null | tail -1 | cut -d= -f2-
}

# --- artifacts-dir validation ---

for bad_dir in "../outside" "/abs/path" "-flag" "..\\outside" "reports\\..\\outside" "\\abs\\path" "artifacts\\nested" $'bad\tdir' \
  "C:/outside" "C:\\outside" "C:outside"; do
  SC_W="$SC_TMP/artifacts-bad"
  rm -rf "$SC_W" "$SC_W.env"
  mkdir -p "$SC_W"
  OUT=$(sc_run_scope "$SC_W" INPUT_ARTIFACTS_DIR="$bad_dir")
  cmd_status=$?
  assert_eq_sc "$cmd_status" "2" "scope: artifacts-dir '$bad_dir' exits 2"
  assert_contains "$OUT" "artifacts-dir must be a relative path inside the workspace" \
    "scope: artifacts-dir '$bad_dir' error is clear"
  if [ ! -s "$SC_W.env" ]; then
    pass "scope: artifacts-dir '$bad_dir' writes no env"
  else
    fail "scope: artifacts-dir '$bad_dir' writes no env" "env: $(cat "$SC_W.env")"
  fi
done

SC_W="$SC_TMP/artifacts-command"
mkdir -p "$SC_W"
OUT=$(sc_run_scope "$SC_W" INPUT_ARTIFACTS_DIR=$'bad\n::warning::injected')
assert_contains "$OUT" "got: bad%0A::warning::injected" \
  "scope: a line break in artifacts-dir cannot start a workflow command"

SC_W="$SC_TMP/artifacts-good"
mkdir -p "$SC_W"
sc_run_scope "$SC_W" INPUT_ARTIFACTS_DIR=".var/fallow" >/dev/null
assert_eq_sc "$(sc_env_value "$SC_W.env" FALLOW_ARTIFACTS_DIR)" ".var/fallow" \
  "scope: exports the validated artifacts-dir"
SC_W="$SC_TMP/artifacts-default"
mkdir -p "$SC_W"
sc_run_scope "$SC_W" INPUT_ARTIFACTS_DIR="" >/dev/null
assert_eq_sc "$(sc_env_value "$SC_W.env" FALLOW_ARTIFACTS_DIR)" "." \
  "scope: an empty artifacts-dir becomes ."

# --- Input validation before Git ---

SC_W="$SC_TMP/option-ref"
mkdir -p "$SC_W"
OUT=$(sc_run_scope "$SC_W" PATH="$SC_TMP/fakegit:$SC_BIN:$PATH" FAKE_GIT_LOG="$SC_W.git" \
  INPUT_CHANGED_SINCE="-main")
cmd_status=$?
assert_eq_sc "$cmd_status" "2" "scope: rejects option-like changed-since"
assert_contains "$OUT" "::error::changed-since must not begin with '-'" \
  "scope: option-like changed-since error is stable"
if [ ! -s "$SC_W.git" ] && [ ! -s "$SC_W.env" ]; then
  pass "scope: rejects option-like changed-since before Git and env writes"
else
  fail "scope: rejects option-like changed-since before Git and env writes" "git or env was used"
fi

SC_W="$SC_TMP/control-diff"
mkdir -p "$SC_W"
OUT=$(sc_run_scope "$SC_W" INPUT_DIFF_FILE=$'reports/diff\nINJECTED=value')
cmd_status=$?
assert_eq_sc "$cmd_status" "2" "scope: rejects control characters in diff-file"
assert_contains "$OUT" "::error::diff-file must not contain ASCII control characters" \
  "scope: diff-file control-character error is stable"

# --- Standalone run ---

SC_W="$SC_TMP/standalone"
mkdir -p "$SC_W"
OUT=$(cd "$SC_W" && env -u GITHUB_ENV -u GITHUB_OUTPUT PATH="$SC_BIN:$PATH" \
  RUNNER_TEMP="$SC_W.runner" bash "$SC_SCRIPTS/scope.sh" 2>&1)
cmd_status=$?
assert_eq_sc "$cmd_status" "0" "scope: runs by itself without GITHUB_ENV"

# --- Real Git: root-relative diff, scope files outside the worktree ---

SC_REPO="$SC_TMP/repo"
sc_git init -q -b main "$SC_REPO"
mkdir -p "$SC_REPO/packages/app/src" "$SC_REPO/packages/other"
echo "export const a = 0;" > "$SC_REPO/packages/app/src/a.ts"
echo "export const b = 0;" > "$SC_REPO/packages/other/b.ts"
sc_git -C "$SC_REPO" add . && sc_git -C "$SC_REPO" commit -qm base
SC_BASE=$(sc_git -C "$SC_REPO" rev-parse HEAD)
echo "export const a = 1;" > "$SC_REPO/packages/app/src/a.ts"
echo "export const b = 1;" > "$SC_REPO/packages/other/b.ts"
sc_git -C "$SC_REPO" add . && sc_git -C "$SC_REPO" commit -qm change

OUT=$(sc_run_scope "$SC_REPO" INPUT_ROOT="packages/app" INPUT_CHANGED_SINCE="$SC_BASE" \
  INPUT_ARTIFACTS_DIR="fallow-artifacts")
cmd_status=$?
assert_eq_sc "$cmd_status" "0" "scope: real Git run exits 0"
SC_STATUS=$(cd "$SC_REPO" && sc_git status --porcelain --untracked-files=all)
assert_eq_sc "$SC_STATUS" "" "scope: the scope step writes nothing in the worktree"
SC_DIFF="$SC_REPO.runner/fallow-scope/pr.diff"
assert_eq_sc "$(sc_env_value "$SC_REPO.env" FALLOW_DIFF_FILE)" "$SC_DIFF" \
  "scope: exports FALLOW_DIFF_FILE in the scope directory"
assert_eq_sc "$(sc_env_value "$SC_REPO.env" FALLOW_SCOPE_CHANGED_SINCE)" "$SC_BASE" \
  "scope: exports FALLOW_SCOPE_CHANGED_SINCE"
assert_eq_sc "$(sc_env_value "$SC_REPO.env" FALLOW_CHANGED_FILES_FILE)" \
  "$SC_REPO.runner/fallow-scope/changed-files.json" \
  "scope: exports FALLOW_CHANGED_FILES_FILE in the scope directory"
assert_contains "$(cat "$SC_DIFF" 2>/dev/null)" "+++ b/src/a.ts" \
  "scope: the Git diff is root-relative"
assert_not_contains "$(cat "$SC_DIFF" 2>/dev/null)" "other/b.ts" \
  "scope: the Git diff drops files outside the root"
if jq -e '. == ["src/a.ts"]' "$SC_REPO.runner/fallow-scope/changed-files.json" >/dev/null 2>&1; then
  pass "scope: the changed files are root-relative"
else
  fail "scope: the changed files are root-relative" \
    "got: $(cat "$SC_REPO.runner/fallow-scope/changed-files.json" 2>/dev/null || echo absent)"
fi

# analyze.sh copies the scope files into artifacts-dir with the old names.
OUT=$(sc_run_analyze "$SC_REPO" INPUT_ROOT="packages/app" INPUT_COMMAND="dead-code" \
  INPUT_FORMAT="json" INPUT_ARTIFACTS_DIR="fallow-artifacts" INPUT_CHANGED_SINCE="")
cmd_status=$?
assert_eq_sc "$cmd_status" "0" "scope: analyze after the scope step exits 0"
if cmp -s "$SC_DIFF" "$SC_REPO/fallow-artifacts/fallow-pr.diff"; then
  pass "analyze: copies the scope diff to fallow-pr.diff"
else
  fail "analyze: copies the scope diff to fallow-pr.diff" "copy missing or different"
fi
if cmp -s "$SC_REPO.runner/fallow-scope/changed-files.json" "$SC_REPO/fallow-artifacts/fallow-changed-files.json"; then
  pass "analyze: copies the changed files to fallow-changed-files.json"
else
  fail "analyze: copies the changed files to fallow-changed-files.json" "copy missing or different"
fi
assert_contains "$(cat "$SC_REPO/mock-args")" "--changed-since $SC_BASE" \
  "analyze: uses the changed-since of the scope step"
assert_contains "$(cat "$SC_REPO.output")" "changed_since=$SC_BASE" \
  "analyze: writes the changed_since output from the scope step"

# A second run in the same job must not reuse files of the first run.
OUT=$(sc_run_scope "$SC_REPO" INPUT_ROOT="packages/app" INPUT_CHANGED_SINCE="")
if [ ! -e "$SC_DIFF" ] && [ ! -e "$SC_REPO.runner/fallow-scope/changed-files.json" ]; then
  pass "scope: removes the scope files of an earlier run"
else
  fail "scope: removes the scope files of an earlier run" "stale scope files remain"
fi

# --- gh pr diff fallback: root-relative paths ---

SC_W="$SC_TMP/gh-diff"
mkdir -p "$SC_W/packages/app" "$SC_TMP/gh-diff-bin"
cat > "$SC_TMP/gh-diff-bin/gh" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "pr" ] && [ "${2:-}" = "diff" ]; then
  cat <<'DIFF'
diff --git a/packages/app/src/a.ts b/packages/app/src/a.ts
index 1111111..2222222 100644
--- a/packages/app/src/a.ts
+++ b/packages/app/src/a.ts
@@ -1 +1 @@
-export const a = 0;
+export const a = 1;
diff --git a/packages/other/b.ts b/packages/other/b.ts
index 1111111..2222222 100644
--- a/packages/other/b.ts
+++ b/packages/other/b.ts
@@ -1 +1 @@
-export const b = 0;
+export const b = 1;
diff --git a/packages/app/src/new.ts b/packages/app/src/new.ts
new file mode 100644
--- /dev/null
+++ b/packages/app/src/new.ts
@@ -0,0 +1 @@
+export const n = 1;
diff --git a/packages/app/src/old.ts b/packages/app/src/renamed.ts
similarity index 90%
rename from packages/app/src/old.ts
rename to packages/app/src/renamed.ts
DIFF
  exit 0
fi
if [ "${1:-}" = "api" ]; then
  printf '%s\n' '["packages/app/src/a.ts"]' '["packages/other/b.ts"]'
  exit 0
fi
exit 0
SH
chmod +x "$SC_TMP/gh-diff-bin/gh"
OUT=$(sc_run_scope "$SC_W" PATH="$SC_TMP/gh-diff-bin:$SC_TMP/fakegit:$SC_BIN:$PATH" \
  FAKE_GIT_FAIL_DIFF=1 INPUT_ROOT="packages/app" INPUT_CHANGED_SINCE="base1234" \
  PR_NUMBER="7" GH_REPO="owner/repo" GH_TOKEN="test")
SC_DIFF_TEXT=$(cat "$SC_W.runner/fallow-scope/pr.diff" 2>/dev/null)
assert_contains "$SC_DIFF_TEXT" "diff --git a/src/a.ts b/src/a.ts" \
  "scope: gh pr diff fallback strips the root from the diff header"
assert_contains "$SC_DIFF_TEXT" "+++ b/src/a.ts" \
  "scope: gh pr diff fallback strips the root from the new path"
assert_contains "$SC_DIFF_TEXT" "--- a/src/a.ts" \
  "scope: gh pr diff fallback strips the root from the old path"
assert_contains "$SC_DIFF_TEXT" "+++ b/src/new.ts" \
  "scope: gh pr diff fallback keeps an added file"
assert_contains "$SC_DIFF_TEXT" "rename to src/renamed.ts" \
  "scope: gh pr diff fallback strips the root from a rename"
assert_not_contains "$SC_DIFF_TEXT" "packages/" \
  "scope: gh pr diff fallback drops files outside the root"
assert_contains "$SC_DIFF_TEXT" "+export const a = 1;" \
  "scope: gh pr diff fallback keeps the hunks"

# Real Git output: a rename into the root, a rename out of it, and names that
# Git puts in quotes. The root also has a name that Git quotes.
SC_W="$SC_TMP/diff-names"
SC_ROOT_NAME=$'packages/caf\303\251'
mkdir -p "$SC_W/$SC_ROOT_NAME/src" "$SC_W/other"
(
  cd "$SC_W" || exit 1
  sc_git init -q
  git config core.quotePath true
  for name in "other/in.ts" "other/pure.ts" "$SC_ROOT_NAME/src/out.ts" "$SC_ROOT_NAME/src/with space.ts" \
      "$SC_ROOT_NAME/src/a b/x.ts" "$SC_ROOT_NAME/src/same.ts"; do
    mkdir -p "$(dirname -- "$name")"
    printf 'export const a = "%s";\nexport const b = 1;\nexport const c = 1;\n' "$name" > "$name"
  done
  sc_git add -A && sc_git commit -qm base
  sc_git mv other/in.ts "$SC_ROOT_NAME/src/in.ts"
  printf 'export const added = 1;\n' >> "$SC_ROOT_NAME/src/in.ts"
  sc_git mv other/pure.ts "$SC_ROOT_NAME/src/pure.ts"
  sc_git mv "$SC_ROOT_NAME/src/out.ts" other/out.ts
  sc_git mv "$SC_ROOT_NAME/src/same.ts" "$SC_ROOT_NAME/src/same b.ts"
  printf '++ b/packages/content\n' >> "$SC_ROOT_NAME/src/with space.ts"
  printf 'export const d = 1;\n' >> "$SC_ROOT_NAME/src/a b/x.ts"
  sc_git add -A && sc_git commit -qm change
  . "$SC_SCRIPTS/scope.sh"
  sc_git diff -M HEAD~1 HEAD | rebase_diff_to_root "$SC_ROOT_NAME/" > "$SC_TMP/diff-names.rebased"
)
SC_DIFF_TEXT=$(cat "$SC_TMP/diff-names.rebased")
assert_contains "$SC_DIFF_TEXT" 'diff --git a/other/in.ts "b/src/in.ts"' \
  "scope: the PR diff keeps a changed file that moves into the root"
assert_contains "$SC_DIFF_TEXT" '+++ "b/src/in.ts"' \
  "scope: a file that moves into the root gets a path relative to the root"
assert_contains "$SC_DIFF_TEXT" '+export const added = 1;' \
  "scope: a file that moves into the root keeps its changed lines"
assert_not_contains "$SC_DIFF_TEXT" 'rename from other/' \
  "scope: a file that moves into the root names no base file outside the root"
assert_not_contains "$SC_DIFF_TEXT" 'pure.ts' \
  "scope: the PR diff drops an unchanged file that moves into the root"
assert_not_contains "$SC_DIFF_TEXT" "out.ts" "scope: the PR diff drops a rename out of the root"
assert_contains "$SC_DIFF_TEXT" 'diff --git "a/src/with space.ts" "b/src/with space.ts"' \
  "scope: the PR diff strips a quoted root from the header"
assert_contains "$SC_DIFF_TEXT" '--- "a/src/a b/x.ts"' \
  "scope: the PR diff strips a quoted root from the old path"
assert_contains "$SC_DIFF_TEXT" '+++ "b/src/a b/x.ts"' \
  "scope: the PR diff strips a quoted root from the new path"
assert_contains "$SC_DIFF_TEXT" 'diff --git "a/src/same.ts" "b/src/same b.ts"' \
  "scope: the PR diff strips a quoted root from a rename"
assert_contains "$SC_DIFF_TEXT" '+++ b/packages/content' \
  "scope: the PR diff keeps a hunk line that looks like a header"
assert_not_contains "$SC_DIFF_TEXT" 'packages/caf\303' "scope: the PR diff has no path with the quoted root"

# A PR job with auto-changed-since: false and no changed-since has no base ref,
# but the comment and the review still filter on the PR diff.
SC_W="$SC_TMP/gh-diff-no-auto"
mkdir -p "$SC_W/packages/app"
sc_run_scope "$SC_W" PATH="$SC_TMP/gh-diff-bin:$SC_TMP/fakegit:$SC_BIN:$PATH" \
  INPUT_ROOT="packages/app" INPUT_CHANGED_SINCE="" INPUT_AUTO_CHANGED_SINCE="false" \
  EVENT_NAME="pull_request" PR_NUMBER="7" GH_REPO="owner/repo" GH_TOKEN="test" > /dev/null
assert_eq_sc "$(sc_env_value "$SC_W.env" FALLOW_DIFF_FILE)" "$SC_W.runner/fallow-scope/pr.diff" \
  "scope: a PR without changed-since still exports the PR diff"
assert_contains "$(cat "$SC_W.runner/fallow-scope/pr.diff" 2>/dev/null)" "+++ b/src/a.ts" \
  "scope: the PR diff without changed-since is rebased onto the root"
assert_eq_sc "$(sc_env_value "$SC_W.env" FALLOW_SCOPE_CHANGED_SINCE)" "" \
  "scope: a PR without changed-since sets no base ref"

# `root: ./` names the workspace root, so the PR diff keeps its paths.
SC_W="$SC_TMP/gh-diff-dot-slash"
mkdir -p "$SC_W"
OUT=$(sc_run_scope "$SC_W" PATH="$SC_TMP/gh-diff-bin:$SC_TMP/fakegit:$SC_BIN:$PATH" \
  INPUT_ROOT="./" INPUT_CHANGED_SINCE="" INPUT_AUTO_CHANGED_SINCE="false" \
  EVENT_NAME="pull_request" PR_NUMBER="7" GH_REPO="owner/repo" GH_TOKEN="test")
assert_contains "$(cat "$SC_W.runner/fallow-scope/pr.diff" 2>/dev/null)" "+++ b/packages/app/src/a.ts" \
  "scope: root ./ keeps the repository-relative PR diff"
assert_not_contains "$OUT" "outside GITHUB_WORKSPACE" \
  "scope: root ./ gives no outside-the-workspace warning"

# --- Config-change unscope and explicit scope ---

# Make a repository in <work> with a base commit and a commit that adds
# <changed file>. Prints the base commit. The tag `manual-base` names it too.
sc_change_repo() {
  local work=$1 changed=$2
  rm -rf "$work"
  mkdir -p "$(dirname -- "$work/$changed")"
  (
    cd "$work" || exit 1
    sc_git init -q
    sc_git commit -q --allow-empty -m base
    sc_git tag manual-base
    sc_git rev-parse HEAD
    echo changed > "$changed"
    sc_git add -- "$changed"
    sc_git commit -qm change
  )
}

# Run the scope step and then the analysis with the step env of action.yml.
# <work>.base holds the base commit.
run_scope_case() {
  local case_name=$1
  local changed_files=$2
  local baseline=$3
  local changed_since=$4
  local diff_file=$5
  local root=${6:-.}
  local config=${7:-}
  local args=${8:-}
  local work="$SC_TMP/scope-$case_name"
  local base
  base=$(sc_change_repo "$work" "$changed_files")
  printf '%s' "$base" > "$work.base"
  mkdir -p "$work/$root"
  rm -f "$work.env" "$work.output"
  if [ -n "$diff_file" ]; then
    printf '%s\n' 'diff --git a/src/a.ts b/src/a.ts' > "$diff_file"
  fi
  local -a step_env=(
    PATH="$SC_BIN:$PATH"
    INPUT_ROOT="$root"
    INPUT_CONFIG="$config"
    INPUT_COMMAND="dead-code"
    INPUT_AUTO_CHANGED_SINCE="true"
    INPUT_CHANGED_SINCE="$changed_since"
    EVENT_NAME="pull_request"
    PR_BASE_SHA="$base"
    INPUT_BASELINE="$baseline"
    INPUT_ARGS="$args"
  )
  sc_run_scope "$work" "${step_env[@]}" INPUT_DIFF_FILE="$diff_file"
  sc_run_analyze "$work" "${step_env[@]}" INPUT_FORMAT="json"
}

OUT=$(run_scope_case "config-baseline-auto" ".fallowrc.json" "baseline.json" "" "")
ARGS=$(cat "$SC_TMP/scope-config-baseline-auto/mock-args")
OUTPUTS=$(cat "$SC_TMP/scope-config-baseline-auto.output")
ENV_OUT=$(cat "$SC_TMP/scope-config-baseline-auto.env")
assert_not_contains "$ARGS" "--changed-since" "scope: config baseline auto-scope removes changed-since"
if grep -qx 'changed_since=' "$SC_TMP/scope-config-baseline-auto.output"; then
  pass "scope: config baseline auto-scope clears changed_since output"
else
  fail "scope: config baseline auto-scope clears changed_since output" "outputs were: $OUTPUTS"
fi
assert_contains "$ENV_OUT" "FALLOW_DIFF_FILE=$SC_TMP/scope-config-baseline-auto.runner/fallow-scope/pr.diff" \
  "scope: config baseline auto-scope keeps the diff for the mutation run and the review"
assert_contains "$OUT" "The analysis is not limited to the changed files, because the resolved Fallow config changed" "scope: config baseline auto-scope warns"

OUT=$(run_scope_case "source-baseline-auto" "src/a.ts" "baseline.json" "" "")
ARGS=$(cat "$SC_TMP/scope-source-baseline-auto/mock-args")
OUTPUTS=$(cat "$SC_TMP/scope-source-baseline-auto.output")
ENV_OUT=$(cat "$SC_TMP/scope-source-baseline-auto.env")
BASE=$(cat "$SC_TMP/scope-source-baseline-auto.base")
assert_contains "$ARGS" "--changed-since $BASE" "scope: source baseline auto-scope keeps changed-since"
assert_contains "$OUTPUTS" "changed_since=$BASE" "scope: source baseline auto-scope keeps changed_since output"
assert_contains "$ENV_OUT" "FALLOW_DIFF_FILE=" "scope: source baseline auto-scope writes auto diff file"
assert_contains "$OUT" "Fallow analyzes the files changed since the PR base ${BASE:0:7}." "scope: auto-scope notice names the base"

# A baseline that only the `baselines` config section names counts the same
# as the input (issue #5726).
OUT=$(MOCK_CONFIG_JSON='{"baselines":{"deadCode":"fallow-baselines/dead-code.json"}}' \
  run_scope_case "config-section-baseline-auto" ".fallowrc.json" "" "" "")
ARGS=$(cat "$SC_TMP/scope-config-section-baseline-auto/mock-args")
assert_not_contains "$ARGS" "--changed-since" "scope: config section baseline auto-scope removes changed-since"
assert_contains "$OUT" "The analysis is not limited to the changed files, because the resolved Fallow config changed" \
  "scope: config section baseline auto-scope warns"

# `--no-baseline` turns the config baselines off, so the run stays scoped.
OUT=$(MOCK_CONFIG_JSON='{"baselines":{"deadCode":"fallow-baselines/dead-code.json"}}' \
  run_scope_case "config-section-no-baseline-flag" ".fallowrc.json" "" "" "" "." "" "--no-baseline")
ARGS=$(cat "$SC_TMP/scope-config-section-no-baseline-flag/mock-args")
BASE=$(cat "$SC_TMP/scope-config-section-no-baseline-flag.base")
assert_contains "$ARGS" "--changed-since $BASE" "scope: --no-baseline keeps changed-since with a config section baseline"

OUT=$(MOCK_CONFIG_JSON='{"baselines":{"deadCode":"fallow-baselines/dead-code.json"}}' \
  run_scope_case "config-section-multiline" ".fallowrc.json" "" "" "" "." "" $'--no-cache\n--no-baseline')
ARGS=$(cat "$SC_TMP/scope-config-section-multiline/mock-args")
BASE=$(cat "$SC_TMP/scope-config-section-multiline.base")
assert_contains "$ARGS" "--changed-since $BASE" "scope: a later --no-baseline keeps changed-since with a config section baseline"

OUT=$(run_scope_case "config-no-baseline" ".fallowrc.json" "" "" "")
ARGS=$(cat "$SC_TMP/scope-config-no-baseline/mock-args")
OUTPUTS=$(cat "$SC_TMP/scope-config-no-baseline.output")
BASE=$(cat "$SC_TMP/scope-config-no-baseline.base")
assert_contains "$ARGS" "--changed-since $BASE" "scope: config without baseline keeps changed-since"
assert_contains "$OUTPUTS" "changed_since=$BASE" "scope: config without baseline keeps changed_since output"

# The scope step still gets the PR diff, for the mutation run and the inline
# review. The PR comment must not filter on it (issue #7329).
SC_W="$SC_TMP/config-baseline-pr"
# Arguments: <changed file> <render format> <environment of the scope step...>
sc_render_diff() {
  local base format=$2
  base=$(sc_change_repo "$SC_W" "$1")
  shift 2
  mkdir -p "$SC_W/packages/app"
  rm -f "$SC_W.env"
  sc_run_scope "$SC_W" INPUT_ROOT="packages/app" INPUT_COMMAND="dead-code" INPUT_BASELINE="baseline.json" \
    INPUT_AUTO_CHANGED_SINCE="true" EVENT_NAME="pull_request" PR_BASE_SHA="$base" "$@" > /dev/null
  echo '{}' > "$SC_W/results.json"
  (
    cd "$SC_W" || exit 1
    while IFS= read -r line; do export "${line?}"; done < "$SC_W.env"
    # shellcheck disable=SC2329 # render_with_fallow calls this stub.
    fallow() { printf 'diff=%s\n' "${FALLOW_DIFF_FILE:-}"; }
    . "$SC_SCRIPTS/render-common.sh"
    FALLOW_RESULTS_FILE=results.json
    render_with_fallow "$format" out.txt err.txt test > /dev/null
    cat out.txt
  )
}
SC_PR_DIFF="$SC_W.runner/fallow-scope/pr.diff"
assert_eq_sc "$(sc_render_diff .fallowrc.json pr-comment-github)" "diff=" \
  "scope: the PR comment of a config baseline run has no diff filter"
assert_eq_sc "$(sc_env_value "$SC_W.env" FALLOW_DIFF_FILE)" "$SC_PR_DIFF" \
  "scope: a config baseline run keeps the PR diff for the mutation run"
if [ -f "$SC_PR_DIFF" ] && [ ! -s "$SC_PR_DIFF" ]; then
  pass "scope: the diff is empty when the PR changes no file under the root"
else
  fail "scope: the diff is empty when the PR changes no file under the root" "$(cat "$SC_PR_DIFF" 2>&1)"
fi
assert_eq_sc "$(sc_render_diff .fallowrc.json review-github)" "diff=$SC_PR_DIFF" \
  "scope: the review of a config baseline run keeps the diff filter"
assert_eq_sc "$(sc_render_diff packages/app/src/a.ts pr-comment-github)" "diff=$SC_PR_DIFF" \
  "scope: the PR comment of a scoped run keeps the diff filter"

# The rule compares the resolved config fingerprint between HEAD and base.
# When the base commit is absent (API path), it returns a complete reason phrase
# so the whole project is analyzed.
# Arguments: <name> <changed: yes|no> <files at the base> <change> <root> <config> <mode>
check_changed_config() {
  local work="$SC_TMP/changed-config" file actual expected_git=""
  [ "$2" = "yes" ] && expected_git="the resolved Fallow config changed"
  rm -rf "$work"
  mkdir -p "$work/pkg/app/src" "$work/pkg/app/ci" "$work/pkg/other" "$work/ci"
  actual=$(
    cd "$work" || exit 1
    export PATH="$SC_BIN:$PATH"
    . "$SC_SCRIPTS/scope.sh"
    sc_git init -q
    touch pkg/app/src/.keep
    for file in $3; do
      if [ "$file" = "${file%+}" ]; then echo '{}' > "$file"; else echo '{"extends":[]}' > "${file%+}"; fi
    done
    [ "${7:-}" != git ] || ln -s ci/own.json .fallowrc.json
    ln -s pkg/app via
    sc_git add -A
    sc_git commit -q --allow-empty -m base
    eval "$4"
    sc_git add -A
    sc_git commit -qm change
    list=$(git diff --no-renames --name-only -z HEAD~1 HEAD | jq -Rs 'split("\u0000")')
    config=${6/WORKSPACE/$work}
    printf 'git=%s' "$(changed_fallow_config HEAD~1 "$5" "$config" "")"
    [ "${7:-}" = git ] || printf ' api=%s' "$(changed_fallow_config 0000000000000000000000000000000000000001 "$5" "$config" "$list")"
  )
  if [ "${7:-}" = git ]; then
    assert_eq_sc "$actual" "git=$expected_git" "scope: changed config: $1"
  else
    assert_eq_sc "$actual" "git=$expected_git api=the base commit is unavailable to compare the Fallow config" "scope: changed config: $1"
  fi
}
check_changed_config "root config" yes "" "echo x > .fallowrc.json" .
check_changed_config "parent of the root" yes "" "echo x > .fallowrc.json" pkg/app
check_changed_config "nearest parent" yes "" "echo x > pkg/.fallow.toml" ./pkg/app/
check_changed_config "renamed config" yes .fallowrc.json "git mv .fallowrc.json old.json" pkg/app
check_changed_config "deleted config" yes "pkg/app/fallow.toml .fallowrc.json" "rm pkg/app/fallow.toml; echo '{\"entry\":[\"a\"]}' > .fallowrc.json" pkg/app
check_changed_config "new config hides the parent" yes .fallowrc.json "echo x > pkg/app/.fallowrc.json" pkg/app
check_changed_config "inactive parent" no ".fallowrc.json pkg/app/fallow.toml" "echo x > .fallowrc.json" pkg/app
check_changed_config "lower precedence" no ".fallowrc.json fallow.toml" "echo x > fallow.toml" .
check_changed_config "config of another package" no "" "echo x > pkg/other/.fallowrc.json" pkg/app
check_changed_config "source file" no .fallowrc.json "echo x > pkg/app/src/a.ts" pkg/app
for config in ci/own.json ./ci//own.json ci/../ci/own.json WORKSPACE/ci/own.json; do
  check_changed_config "explicit $config" yes ci/own.json "echo x > ci/own.json" pkg/app "$config"
done
check_changed_config "special characters" yes "" "echo x > 'ci/a [b]*.json'" . 'ci/a [b]*.json'
check_changed_config "explicit config hides the root config" no ci/own.json "echo x > .fallowrc.json" . ci/own.json
check_changed_config "same name under the root" no ci/own.json "echo x > pkg/app/ci/own.json" pkg/app ci/own.json
echo '{}' > "$SC_TMP/outside-own.json"
check_changed_config "explicit config outside the checkout" no "" "echo x > .fallowrc.json" . "$SC_TMP/outside-own.json"
check_changed_config "a link before two dots" yes pkg/own.json "echo x > pkg/own.json" . via/../own.json
check_changed_config "the target of a linked config" yes ci/own.json "echo x > ci/own.json" pkg/app "" git
mkdir -p "$SC_TMP/sibling"
sc_git -C "$SC_TMP/sibling" init -q
echo '{}' > "$SC_TMP/sibling/.fallowrc.json"
check_changed_config "explicit config of another repository" no "" "echo x > .fallowrc.json" . "$SC_TMP/sibling/.fallowrc.json"

# Without the base commit, the whole project is in scope.
SC_W="$SC_TMP/config-api"
# The list of a large pull request is longer than one argument can be.
sc_api_stub "$SC_W.bin/gh" "$(jq -nc '[{filename: "old.json", previous_filename: ".fallowrc.json"}]
  + [range(3000) | {filename: "src/generated/a-long-directory-name-for-each-file/module-\(.).ts"}]')"
sc_change_repo "$SC_W" src/a.ts > /dev/null
OUT=$(sc_run_scope "$SC_W" PATH="$SC_W.bin:$SC_BIN:$PATH" INPUT_COMMAND="dead-code" INPUT_BASELINE="baseline.json" \
  INPUT_AUTO_CHANGED_SINCE="true" EVENT_NAME="pull_request" PR_BASE_SHA="0000000000000000000000000000000000000001" \
  PR_NUMBER="7" GH_REPO="owner/repo" GH_TOKEN="test")
assert_contains "$OUT" "is not limited to the changed files, because the base commit is unavailable to compare the Fallow config" "scope: missing base commit removes auto-scope"

# analyze.sh resolves the scope itself when the scope step did not run.
SC_W="$SC_TMP/config-direct"
BASE=$(sc_change_repo "$SC_W" .fallowrc.json)
sc_run_analyze "$SC_W" INPUT_ROOT=. INPUT_COMMAND="dead-code" INPUT_BASELINE="baseline.json" INPUT_FORMAT="json" \
  INPUT_AUTO_CHANGED_SINCE="true" EVENT_NAME="pull_request" PR_BASE_SHA="$BASE" > /dev/null
assert_not_contains "$(cat "$SC_W/mock-args")" "--changed-since" "scope: a direct analysis has no automatic scope"
assert_eq_sc "$(cat "$SC_W/mock-diff")" "diff=" "scope: a direct analysis has no diff filter"

# A combined run reads the dead-code baseline only for `dead-code` and
# `architecture`. Other analyses keep the automatic scope (issue #7327).
# Arguments: <case name> <only-analyses> <skip-analyses> <args> <on|off>
# <changed file> <config JSON> <baseline>. The last three are optional.
check_combined_scope() {
  local work="$SC_TMP/scope-$1" out expected="" base
  base=$(sc_change_repo "$work" "${6:-.fallowrc.json}")
  [ "$5" = on ] && expected=$base
  out=$(sc_run_scope "$work" MOCK_CONFIG_JSON="${7:-}" INPUT_COMMAND="" INPUT_BASELINE="${8-baseline.json}" \
    INPUT_ONLY_ANALYSES="$2" INPUT_SKIP_ANALYSES="$3" INPUT_ARGS="$4" \
    INPUT_AUTO_CHANGED_SINCE="true" EVENT_NAME="pull_request" PR_BASE_SHA="$base")
  if grep -qx "FALLOW_SCOPE_CHANGED_SINCE=$expected" "$work.env"; then
    pass "scope: $1 leaves the automatic scope $5"
  else
    fail "scope: $1 leaves the automatic scope $5" "$out"
  fi
}
check_combined_scope "combined-all" "" "" "" off
check_combined_scope "combined-only-health" "health" "" "" on
check_combined_scope "combined-only-list" "duplication,health" "" "" on
check_combined_scope "combined-only-architecture" "health,architecture" "" "" off
check_combined_scope "combined-only-args" "" "" "--only-analyses health --threads 2" on
check_combined_scope "combined-only-args-prefix" "" "" "--only-analyses --report-path-prefix health dead-code" off
check_combined_scope "combined-only-args-prefix-equals" "" "" "--only-analyses --annotations-path-prefix=src health" on
check_combined_scope "combined-args-after-separator" "" "" "-- --only-analyses=health" off
check_combined_scope "combined-only-input-and-args" "health" "" "--only-analyses=dead-code" off
check_combined_scope "combined-skip-both" "" "dead-code,architecture" "" on
check_combined_scope "combined-skip-args" "" "" "--skip-analyses dead-code --skip-analyses=architecture" on
check_combined_scope "combined-skip-dead-code" "" "dead-code" "" off
check_combined_scope "combined-skip-health" "" "health" "" off
check_combined_scope "config-in-args" "" "" "--config ci/own.json" off ci/own.json
check_combined_scope "short-config-in-args" "" "" "-cci/own.json" off ci/own.json
check_combined_scope "short-config-equals-in-args" "" "" "-c=ci/own.json" off ci/own.json
check_combined_scope "baseline-in-args" "" "" "--baseline=b.json" off .fallowrc.json "" ""
check_combined_scope "baseline-path-after-separator" "" "" "-- --baseline" on .fallowrc.json "" ""
check_combined_scope "no-baseline-path-after-separator" "" "" "-- --no-baseline" off .fallowrc.json '{"baselines":{"deadCode":"b.json"}}' ""

# The scope step sees an input only when `action.yml` maps it.
SC_SCOPE_STEP=$(awk '/^      id: scope$/ { on = 1 } on && /^      run:/ { exit } on' "$DIR/../../action.yml")
for name in $(grep -oE '\$\{INPUT_[A-Z_]+' "$SC_SCRIPTS/scope.sh" | tr -d '${' | sort -u); do
  assert_contains "$SC_SCOPE_STEP" " $name: " "scope: action.yml maps $name to the scope step"
done
for name in only-analyses skip-analyses; do
  assert_contains "$SC_SCOPE_STEP" \
    "INPUT_$(printf '%s' "$name" | tr 'a-z-' 'A-Z_'): \${{ inputs.$name }}" \
    "scope: action.yml gives $name its own input"
done

OUT=$(run_scope_case "explicit-config-root-prefix" "packages/app/config/fallow.jsonc" "baseline.json" "" "" "packages/app" "packages/app/config/fallow.jsonc")
ARGS=$(cat "$SC_TMP/scope-explicit-config-root-prefix/mock-args")
assert_not_contains "$ARGS" "--changed-since" "scope: explicit config path with root prefix removes auto changed-since"
assert_contains "$OUT" "because the resolved Fallow config changed" "scope: explicit config path warning names the resolved config"

# Symlinked checkout: absolute root and absolute config through a symlinked
# checkout path still detect config drift (instead of reading HEAD on both sides).
SC_SYM_REAL="$SC_TMP/sym-real"
SC_SYM_LINK="$SC_TMP/sym-link"
rm -rf "$SC_SYM_REAL" "$SC_SYM_LINK"
mkdir -p "$SC_SYM_REAL/pkg/app" "$SC_SYM_REAL/ci"
ln -s "$SC_SYM_REAL" "$SC_SYM_LINK"
(
  cd "$SC_SYM_LINK" || exit 1
  sc_git init -q
  echo '{}' > pkg/app/.fallowrc.json
  echo '{}' > ci/own.json
  sc_git add -A && sc_git commit -qm base
  echo '{"rules":{"unused-file":"off"}}' > pkg/app/.fallowrc.json
  echo '{"rules":{"unused-file":"off"}}' > ci/own.json
  sc_git add -A && sc_git commit -qm change
)
SC_SYM_RES=$(
  cd "$SC_SYM_LINK" || exit 1
  export PATH="$SC_BIN:$PATH"
  . "$SC_SCRIPTS/scope.sh"
  printf 'root=%s|cfg=%s' \
    "$(changed_fallow_config HEAD~1 "$SC_SYM_LINK/pkg/app" "" "")" \
    "$(changed_fallow_config HEAD~1 "$SC_SYM_LINK/pkg/app" "$SC_SYM_LINK/ci/own.json" "")"
)
assert_eq_sc "$SC_SYM_RES" "root=the resolved Fallow config changed|cfg=the resolved Fallow config changed" \
  "scope: symlinked checkout detects drift for absolute root and absolute config"
# Even when invoked from the physical repo path with a symlinked absolute path,
# fail closed instead of silently reading HEAD on both sides.
SC_SYM_FAILCLOSED=$(
  cd "$SC_SYM_REAL" || exit 1
  export PATH="$SC_BIN:$PATH"
  . "$SC_SCRIPTS/scope.sh"
  changed_fallow_config HEAD~1 "$SC_SYM_LINK/pkg/app" "" ""
)
assert_eq_sc "$SC_SYM_FAILCLOSED" "the resolved Fallow config changed" \
  "scope: unmapped symlinked absolute path inside repo fails closed"

# Pinned older CLI (4.0.0/4.0.1) returning valid JSON without config_fingerprint
# falls back to path-diff instead of widening every run.
SC_OLD_BIN="$SC_TMP/old-cli-bin"
mkdir -p "$SC_OLD_BIN"
cat > "$SC_OLD_BIN/fallow" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "config" ] && [[ " $* " == *" --resolved "* ]]; then
  printf '{"kind":"resolved-run","schema_version":1}\n'
  exit 0
fi
printf '{}\n'
SH
chmod +x "$SC_OLD_BIN/fallow"
SC_OLD_REPO="$SC_TMP/old-cli-repo"
rm -rf "$SC_OLD_REPO"
mkdir -p "$SC_OLD_REPO/src"
(
  cd "$SC_OLD_REPO" || exit 1
  sc_git init -q
  echo '{}' > .fallowrc.json
  echo 'export const a = 1;' > src/a.ts
  sc_git add -A && sc_git commit -qm base
  echo 'export const a = 2;' > src/a.ts
  sc_git add -A && sc_git commit -qm src-change
  export PATH="$SC_OLD_BIN:$PATH"
  . "$SC_SCRIPTS/scope.sh"
  src_res=$(changed_fallow_config HEAD~1 . "" "")
  echo '{"rules":{"unused-file":"off"}}' > .fallowrc.json
  sc_git add -A && sc_git commit -qm cfg-change
  cfg_res=$(changed_fallow_config HEAD~1 . "" "")
  printf 'src=%s|cfg=%s' "$src_res" "$cfg_res"
) > "$SC_TMP/old-cli-res"
assert_eq_sc "$(cat "$SC_TMP/old-cli-res")" "src=|cfg='.fallowrc.json' changed" \
  "scope: older CLI without config_fingerprint falls back to path-diff"

# The GitHub API list reaches the older CLI fallback as a file, also when Git
# has no diff of the base.
SC_W="$SC_TMP/old-cli-api"
mkdir -p "$SC_W"
sc_api_stub "$SC_TMP/old-cli-api-bin/gh" \
  '[{"filename":"src/a.ts"},{"filename":"packages/x/.fallowrc.json","previous_filename":"fallow.toml"}]'
OUT=$(sc_run_scope "$SC_W" PATH="$SC_OLD_BIN:$SC_TMP/old-cli-api-bin:$SC_TMP/fakegit:$PATH" \
  FAKE_GIT_FAIL_DIFF=1 INPUT_COMMAND=dead-code INPUT_BASELINE=base.json \
  INPUT_AUTO_CHANGED_SINCE=true EVENT_NAME=pull_request PR_BASE_SHA=base1234 \
  PR_NUMBER=7 GH_REPO=owner/repo GH_TOKEN=test)
assert_contains "$OUT" "because 'packages/x/.fallowrc.json' changed" \
  "scope: the older CLI fallback reads the changed files of the GitHub API"
assert_eq_sc "$(jq -c . "$SC_W.runner/fallow-scope/api-changed-files.json" 2>/dev/null)" \
  '["src/a.ts","packages/x/.fallowrc.json","fallow.toml"]' \
  "scope: the API list has the old name of a renamed file"
assert_eq_sc "$(find "$SC_W.runner" -maxdepth 1 -type f | wc -l | tr -d ' ')" "0" \
  "scope: the API fallback removes its temporary files"

# Failing post-checkout hook does not break drift detection and leaves no
# prunable worktree entry behind.
SC_HOOK_REPO="$SC_TMP/hook-repo"
rm -rf "$SC_HOOK_REPO"
mkdir -p "$SC_HOOK_REPO/.git-hooks"
cat > "$SC_HOOK_REPO/.git-hooks/post-checkout" <<'SH'
#!/usr/bin/env bash
exit 99
SH
chmod +x "$SC_HOOK_REPO/.git-hooks/post-checkout"
(
  cd "$SC_HOOK_REPO" || exit 1
  sc_git init -q
  git config core.hooksPath "$SC_HOOK_REPO/.git-hooks"
  echo '{}' > .fallowrc.json
  sc_git add -A && sc_git commit -qm base
  echo '{"rules":{"unused-file":"off"}}' > .fallowrc.json
  sc_git add -A && sc_git commit -qm change
  export PATH="$SC_BIN:$PATH"
  . "$SC_SCRIPTS/scope.sh"
  res=$(changed_fallow_config HEAD~1 . "" "")
  wt_count=$(git worktree list --porcelain | grep -c '^worktree ')
  prunable=$(git worktree list --porcelain | grep -c '^prunable' || true)
  printf 'res=%s|wt=%s|prunable=%s' "$res" "$wt_count" "$prunable"
) > "$SC_TMP/hook-res"
assert_eq_sc "$(cat "$SC_TMP/hook-res")" "res=the resolved Fallow config changed|wt=1|prunable=0" \
  "scope: failing post-checkout hook is bypassed and leaves no prunable worktree"

# Runs without a dead-code baseline (e.g. command: health) skip worktree
# creation and config fingerprint resolution altogether.
SC_NOBL_BIN="$SC_TMP/nobl-bin"
mkdir -p "$SC_NOBL_BIN"
cat > "$SC_NOBL_BIN/fallow" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "config" ] && [[ " $* " == *" --resolved "* ]]; then
  echo "unexpected --resolved call" >> "$SC_NOBL_LOG"
  exit 99
fi
printf '{}\n'
SH
chmod +x "$SC_NOBL_BIN/fallow"
SC_NOBL_W="$SC_TMP/nobl-health"
SC_NOBL_BASE=$(sc_change_repo "$SC_NOBL_W" .fallowrc.json)
SC_NOBL_LOG="$SC_TMP/nobl.log"
rm -f "$SC_NOBL_LOG"
SC_NOBL_OUT=$(SC_NOBL_LOG="$SC_NOBL_LOG" sc_run_scope "$SC_NOBL_W" PATH="$SC_NOBL_BIN:$PATH" \
  INPUT_COMMAND="health" INPUT_BASELINE="" INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="pull_request" PR_BASE_SHA="$SC_NOBL_BASE")
assert_eq_sc "$(test -f "$SC_NOBL_LOG" && echo hit || echo clean)" "clean" \
  "scope: runs without a dead-code baseline skip resolved config comparison"

OUT=$(run_scope_case "config-explicit-changed-since" ".fallowrc.json" "baseline.json" "manual-base" "")
ARGS=$(cat "$SC_TMP/scope-config-explicit-changed-since/mock-args")
OUTPUTS=$(cat "$SC_TMP/scope-config-explicit-changed-since.output")
assert_contains "$ARGS" "--changed-since manual-base" "scope: explicit changed-since is preserved"
assert_contains "$OUTPUTS" "changed_since=manual-base" "scope: explicit changed-since output is preserved"
assert_contains "$OUT" "changed-since limits the comparison" "scope: explicit changed-since warns about baseline drift"

EXPLICIT_DIFF="$SC_TMP/user.diff"
OUT=$(run_scope_case "config-explicit-diff" ".fallowrc.json" "baseline.json" "" "$EXPLICIT_DIFF")
ARGS=$(cat "$SC_TMP/scope-config-explicit-diff/mock-args")
OUTPUTS=$(cat "$SC_TMP/scope-config-explicit-diff.output")
ENV_OUT=$(cat "$SC_TMP/scope-config-explicit-diff.env")
assert_not_contains "$ARGS" "--changed-since" "scope: explicit diff still clears auto changed-since"
if grep -qx 'changed_since=' "$SC_TMP/scope-config-explicit-diff.output"; then
  pass "scope: explicit diff clears auto changed_since output"
else
  fail "scope: explicit diff clears auto changed_since output" "outputs were: $OUTPUTS"
fi
assert_contains "$ENV_OUT" "FALLOW_DIFF_FILE=$EXPLICIT_DIFF" "scope: explicit diff file is preserved"
assert_contains "$OUT" "diff-file limits the comparison" "scope: explicit diff warns about remaining scope"

OUT=$(run_scope_case "newline-filename" $'src/line\nbreak.ts' "" "" "")
CHANGED_FILE="$SC_TMP/scope-newline-filename/fallow-changed-files.json"
if jq -e 'length == 1 and .[0] == "src/line\nbreak.ts"' "$CHANGED_FILE" >/dev/null 2>&1; then
  pass "scope: changed-file JSON preserves newline-bearing filename"
else
  fail "scope: changed-file JSON preserves newline-bearing filename" "got: $(cat "$CHANGED_FILE" 2>/dev/null || echo absent)"
fi

# --- API failure handling (issue #470) ---
# A failed `gh api` call must reach both the changed_files_unavailable output
# of the analyze step and a ::warning:: line, never a silent unscoped run.

API_FAIL_WORK="$SC_TMP/api"
API_FAIL_BIN="$SC_TMP/api-bin"
mkdir -p "$API_FAIL_WORK/packages/app" "$API_FAIL_BIN"

run_api_case() {
  local root=$1
  shift
  rm -f "$API_FAIL_WORK.env" "$API_FAIL_WORK.output" "$API_FAIL_WORK/fallow-changed-files.json"
  local -a step_env=(
    PATH="$API_FAIL_BIN:$SC_TMP/fakegit:$SC_BIN:$PATH"
    FAKE_GIT_FAIL_DIFF=1
    INPUT_ROOT="$root"
    INPUT_COMMAND="dead-code"
    INPUT_CHANGED_SINCE="0000000000000000000000000000000000000000"
    PR_NUMBER="123"
    GH_REPO="owner/repo"
    GH_TOKEN="test"
    "$@"
  )
  sc_run_scope "$API_FAIL_WORK" "${step_env[@]}"
  sc_run_analyze "$API_FAIL_WORK" "${step_env[@]}" INPUT_FORMAT="json" >/dev/null
}

cat > "$API_FAIL_BIN/gh" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "api" ]; then
  case " $* " in
    *" --paginate "*) ;;
    *) echo "missing --paginate" >&2; exit 2 ;;
  esac
  echo "gh: HTTP 500: Internal Server Error (api.github.com/repos/owner/repo/pulls/123/files)" >&2
  exit 1
fi
exit 0
SH
chmod +x "$API_FAIL_BIN/gh"

API_FAIL_STDERR=$(run_api_case ".")
assert_contains "$(cat "$API_FAIL_WORK.output")" "changed_files_unavailable=true" \
  "scope: analyze emits changed_files_unavailable=true on gh api failure"
assert_contains "$API_FAIL_STDERR" "GitHub API call to list PR files failed" \
  "scope: stderr names API failure mode (not shallow-clone)"
assert_contains "$API_FAIL_STDERR" "gh auth status" \
  "scope: warning includes actionable hint (gh auth status)"

sc_api_stub "$API_FAIL_BIN/gh" '[{"filename":"src/a.ts"},{"filename":"src/line\nbreak.ts"},{"filename":"src/quote\"file.ts"},{"filename":"src/back\\slash.ts"}]'

run_api_case "." >/dev/null
if grep -q '^changed_files_unavailable=false$' "$API_FAIL_WORK.output" \
    && ! grep -q '^changed_files_unavailable=true$' "$API_FAIL_WORK.output"; then
  pass "scope: analyze emits changed_files_unavailable=false on gh api success"
else
  fail "scope: analyze emits changed_files_unavailable=false on gh api success" \
    "expected only =false, got: $(grep changed_files_unavailable "$API_FAIL_WORK.output" || echo 'absent')"
fi
API_CHANGED_FILE="$API_FAIL_WORK/fallow-changed-files.json"
if jq -e '
  length == 4
  and .[0] == "src/a.ts"
  and .[1] == "src/line\nbreak.ts"
  and .[2] == "src/quote\"file.ts"
  and .[3] == "src/back\\slash.ts"
' "$API_CHANGED_FILE" >/dev/null 2>&1; then
  pass "scope: API fallback preserves JSON-escaped filenames"
else
  fail "scope: API fallback preserves JSON-escaped filenames" \
    "got: $(cat "$API_CHANGED_FILE" 2>/dev/null || echo absent)"
fi

sc_api_stub "$API_FAIL_BIN/gh" '[{"filename":"packages/app/src/a.ts"},{"filename":"packages/other/src/ignored.ts"}]'

run_api_case "$API_FAIL_WORK/packages/app" GITHUB_WORKSPACE="$API_FAIL_WORK" >/dev/null
if jq -e 'length == 1 and .[0] == "src/a.ts"' "$API_CHANGED_FILE" >/dev/null 2>&1; then
  pass "scope: API fallback scopes changed files for an absolute root"
else
  fail "scope: API fallback scopes changed files for an absolute root" \
    "got: $(cat "$API_CHANGED_FILE" 2>/dev/null || echo absent)"
fi

# The marker must be unconditional so downstream `if:` gates can match on it
# as a positive signal (== 'false') without an absent-or-false ambiguity.
rm -f "$API_FAIL_WORK.env" "$API_FAIL_WORK.output"
sc_run_scope "$API_FAIL_WORK" INPUT_ROOT="." >/dev/null
sc_run_analyze "$API_FAIL_WORK" INPUT_ROOT="." INPUT_COMMAND="dead-code" INPUT_FORMAT="json" >/dev/null
if grep -q '^changed_files_unavailable=false$' "$API_FAIL_WORK.output"; then
  pass "scope: analyze emits changed_files_unavailable=false without changed-since"
else
  fail "scope: analyze emits changed_files_unavailable=false without changed-since" \
    "got: $(grep changed_files_unavailable "$API_FAIL_WORK.output" || echo 'absent')"
fi

# --- Shallow clone merge base for changed-since ---
# A pull_request job checks out the merge commit at depth 1 by default. The CLI
# diffs against merge-base(base, HEAD), so the scope step must fetch enough
# history for that merge base. The fake fallow fails like the real CLI without
# one.

MB_TMP="$SC_TMP/mb"
mkdir -p "$MB_TMP/bin"
cat > "$MB_TMP/bin/fallow" <<'SH'
#!/usr/bin/env bash
base=""
prev=""
for arg in "$@"; do
  [ "$prev" = "--changed-since" ] && base=$arg
  prev=$arg
done
printf "%s\n" "$*" >>mock-args
case "$*" in
  *audit*) ;;
  *) printf '{"protocol_version":1,"exit_code":0,"summary":{"total_findings":0}}\n'; exit 0 ;;
esac
if [ -n "$base" ] && ! git merge-base "$base" HEAD >/dev/null 2>&1; then
  printf '{"error":true,"message":"could not determine changed files for base ref %s: no merge base","exit_code":2}\n' "$base"
  exit 2
fi
printf '%s\n' '{"kind":"audit","protocol_version":1,"exit_code":0,"summary":{"total_findings":0}}'
SH
chmod +x "$MB_TMP/bin/fallow"

# History: main has five commits, a PR branch adds two, main adds one more,
# and the PR merge commit joins the two tips (first parent: the base tip).
sc_git init -q -b main "$MB_TMP/src"
for i in 1 2 3 4 5; do
  echo "$i" > "$MB_TMP/src/f$i.ts"
  sc_git -C "$MB_TMP/src" add . && sc_git -C "$MB_TMP/src" commit -qm "main $i"
done
sc_git -C "$MB_TMP/src" switch -qc feature
for i in 1 2; do
  echo "$i" > "$MB_TMP/src/pr$i.ts"
  sc_git -C "$MB_TMP/src" add . && sc_git -C "$MB_TMP/src" commit -qm "pr $i"
done
sc_git -C "$MB_TMP/src" switch -q main
echo "base" > "$MB_TMP/src/base.ts"
sc_git -C "$MB_TMP/src" add . && sc_git -C "$MB_TMP/src" commit -qm "main base"
MB_BASE=$(sc_git -C "$MB_TMP/src" rev-parse main)
MB_HEAD=$(sc_git -C "$MB_TMP/src" rev-parse feature)
sc_git -C "$MB_TMP/src" -c merge.gpgsign=false merge -q --no-ff feature -m "merge pr"
MB_MERGE=$(sc_git -C "$MB_TMP/src" rev-parse HEAD)
sc_git -C "$MB_TMP/src" reset -q --hard "$MB_BASE"
sc_git -C "$MB_TMP/src" update-ref refs/pull/1/merge "$MB_MERGE"
sc_git clone -q --bare "$MB_TMP/src" "$MB_TMP/remote.git"
# A bare clone copies only branches and tags. Keep the merge commit on a ref,
# as GitHub does, so a fetch by its SHA works with every git version.
sc_git -C "$MB_TMP/remote.git" update-ref refs/pull/1/merge "$MB_MERGE"

# Make a depth-1 checkout of one commit, like actions/checkout does.
mb_checkout() {
  local dir=$1 sha=$2
  sc_git init -q "$dir"
  sc_git -C "$dir" remote add origin "file://$MB_TMP/remote.git"
  sc_git -C "$dir" fetch -q --no-tags --depth=1 origin "$sha"
  sc_git -C "$dir" checkout -q "$sha"
}

run_merge_base_case() {
  local dir=$1
  local -a step_env=(
    PATH="$MB_TMP/bin:$PATH"
    INPUT_ROOT="."
    INPUT_COMMAND="audit"
    INPUT_AUTO_CHANGED_SINCE="true"
    EVENT_NAME="pull_request"
    PR_BASE_SHA="$MB_BASE"
  )
  sc_run_scope "$dir" "${step_env[@]}" || return $?
  sc_run_analyze "$dir" "${step_env[@]}" INPUT_FORMAT="json"
}

mb_checkout "$MB_TMP/merge" "$MB_MERGE"
OUT=$(run_merge_base_case "$MB_TMP/merge")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "merge base: depth-1 merge commit checkout runs audit"
else
  fail "merge base: depth-1 merge commit checkout runs audit" "exit $cmd_status, output: $OUT"
fi
assert_not_contains "$OUT" "no merge base" "merge base: merge commit checkout gets a merge base"
if [ "$(sc_git -C "$MB_TMP/merge" merge-base "$MB_BASE" HEAD 2>/dev/null)" = "$MB_BASE" ]; then
  pass "merge base: merge commit parents give the PR base as merge base"
else
  fail "merge base: merge commit parents give the PR base as merge base" "merge base not found"
fi

mb_checkout "$MB_TMP/head" "$MB_HEAD"
OUT=$(run_merge_base_case "$MB_TMP/head")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "merge base: depth-1 PR head checkout deepens to a merge base"
else
  fail "merge base: depth-1 PR head checkout deepens to a merge base" "exit $cmd_status, output: $OUT"
fi
assert_not_contains "$OUT" "no merge base" "merge base: PR head checkout gets a merge base"

# --- merge_group auto-changed-since ---
MG_WORK="$SC_TMP/merge-group"
mkdir -p "$MG_WORK/src"
sc_git init -q -b main "$MG_WORK"
printf 'export const base = 1;\n' > "$MG_WORK/src/base.ts"
sc_git -C "$MG_WORK" add . && sc_git -C "$MG_WORK" commit -qm "base"
MG_BASE=$(sc_git -C "$MG_WORK" rev-parse HEAD)
printf 'export const queued = 2;\n' > "$MG_WORK/src/queued.ts"
sc_git -C "$MG_WORK" add . && sc_git -C "$MG_WORK" commit -qm "queued"

MG_OUT=$(sc_run_scope "$MG_WORK" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="$MG_BASE")
MG_EXIT=$?
if [ "$MG_EXIT" -eq 0 ]; then
  pass "merge_group: auto-changed-since succeeds"
else
  fail "merge_group: auto-changed-since succeeds" "exit $MG_EXIT: $MG_OUT"
fi
assert_contains "$MG_OUT" "merge group base ${MG_BASE:0:7}" \
  "merge_group: emits notice naming the merge group base SHA"
assert_contains "$(cat "$MG_WORK.env")" "FALLOW_SCOPE_CHANGED_SINCE=${MG_BASE}" \
  "merge_group: exports MERGE_GROUP_BASE_SHA as FALLOW_SCOPE_CHANGED_SINCE"
assert_contains "$(cat "$MG_WORK.runner/fallow-scope/changed-files.json")" "src/queued.ts" \
  "merge_group: scopes changed files against MERGE_GROUP_BASE_SHA"

# Explicit changed-since wins over MERGE_GROUP_BASE_SHA.
MG_EXPLICIT="$SC_TMP/merge-group-explicit"
cp -R "$MG_WORK" "$MG_EXPLICIT"
sc_run_scope "$MG_EXPLICIT" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_CHANGED_SINCE="HEAD~1" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="$MG_BASE" > /dev/null
assert_contains "$(cat "$MG_EXPLICIT.env")" "FALLOW_SCOPE_CHANGED_SINCE=HEAD~1" \
  "merge_group: explicit changed-since takes precedence over MERGE_GROUP_BASE_SHA"

# Missing MERGE_GROUP_BASE_SHA warns and leaves run unscoped.
MG_MISSING="$SC_TMP/merge-group-missing"
cp -R "$MG_WORK" "$MG_MISSING"
MG_MISSING_OUT=$(sc_run_scope "$MG_MISSING" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="")
MG_MISSING_EXIT=$?
if [ "$MG_MISSING_EXIT" -eq 0 ]; then
  pass "merge_group: missing base SHA exits 0"
else
  fail "merge_group: missing base SHA exits 0" "exit $MG_MISSING_EXIT: $MG_MISSING_OUT"
fi
assert_contains "$MG_MISSING_OUT" "merge_group event has no base SHA" \
  "merge_group: warns when MERGE_GROUP_BASE_SHA is empty"
if grep -qx 'FALLOW_SCOPE_CHANGED_SINCE=' "$MG_MISSING.env"; then
  pass "merge_group: leaves FALLOW_SCOPE_CHANGED_SINCE empty when base SHA is missing"
else
  fail "merge_group: leaves FALLOW_SCOPE_CHANGED_SINCE empty when base SHA is missing" "$(cat "$MG_MISSING.env")"
fi

# A second invocation in the same job inherits FALLOW_DIFF_FILE from $GITHUB_ENV
# while passing an explicit empty INPUT_DIFF_FILE. scope.sh must honor the empty
# input and regenerate pr.diff rather than keeping a deleted path.
MG_REPEAT="$SC_TMP/merge-group-repeat"
cp -R "$MG_WORK" "$MG_REPEAT"
sc_run_scope "$MG_REPEAT" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_DIFF_FILE="" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="$MG_BASE" > /dev/null
MG_FIRST_DIFF=$(awk -F= '/^FALLOW_DIFF_FILE=/{v=$2} END{print v}' "$MG_REPEAT.env")
sc_run_scope "$MG_REPEAT" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_DIFF_FILE="" \
  FALLOW_DIFF_FILE="$MG_FIRST_DIFF" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="$MG_BASE" > /dev/null
if [ -s "$MG_REPEAT.runner/fallow-scope/pr.diff" ]; then
  pass "merge_group: repeated invocation regenerates pr.diff when INPUT_DIFF_FILE is empty"
else
  fail "merge_group: repeated invocation regenerates pr.diff when INPUT_DIFF_FILE is empty" "pr.diff missing or empty"
fi

# Option-like MERGE_GROUP_BASE_SHA is rejected in both scope.sh and analyze.sh.
MG_BAD="$SC_TMP/merge-group-bad"
cp -R "$MG_WORK" "$MG_BAD"
MG_BAD_SCOPE_OUT=$(sc_run_scope "$MG_BAD" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="--upload-pack=evil")
MG_BAD_SCOPE_EXIT=$?
if [ "$MG_BAD_SCOPE_EXIT" -eq 2 ]; then
  pass "merge_group: scope.sh rejects option-like MERGE_GROUP_BASE_SHA with exit 2"
else
  fail "merge_group: scope.sh rejects option-like MERGE_GROUP_BASE_SHA with exit 2" "exit $MG_BAD_SCOPE_EXIT: $MG_BAD_SCOPE_OUT"
fi
assert_contains "$MG_BAD_SCOPE_OUT" "changed-since must not begin with '-'" \
  "merge_group: scope.sh reports option-like base SHA error"

MG_BAD_ANALYZE_OUT=$(sc_run_analyze "$MG_BAD" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_FORMAT="json" \
  INPUT_AUTO_CHANGED_SINCE="true" \
  EVENT_NAME="merge_group" \
  MERGE_GROUP_BASE_SHA="--upload-pack=evil")
MG_BAD_ANALYZE_EXIT=$?
if [ "$MG_BAD_ANALYZE_EXIT" -eq 2 ]; then
  pass "merge_group: analyze.sh rejects option-like MERGE_GROUP_BASE_SHA with exit 2"
else
  fail "merge_group: analyze.sh rejects option-like MERGE_GROUP_BASE_SHA with exit 2" "exit $MG_BAD_ANALYZE_EXIT: $MG_BAD_ANALYZE_OUT"
fi

# analyze.sh revalidates FALLOW_SCOPE_CHANGED_SINCE read from GITHUB_ENV.
MG_ENV_INJECT="$SC_TMP/merge-group-env-inject"
cp -R "$MG_WORK" "$MG_ENV_INJECT"
printf 'FALLOW_SCOPE_CHANGED_SINCE=--upload-pack=evil\n' > "$MG_ENV_INJECT.env"
MG_ENV_OUT=$(sc_run_analyze "$MG_ENV_INJECT" \
  INPUT_ROOT="." \
  INPUT_COMMAND="dead-code" \
  INPUT_FORMAT="json" \
  INPUT_AUTO_CHANGED_SINCE="false")
MG_ENV_EXIT=$?
if [ "$MG_ENV_EXIT" -eq 2 ]; then
  pass "analyze.sh rejects option-like FALLOW_SCOPE_CHANGED_SINCE from GITHUB_ENV"
else
  fail "analyze.sh rejects option-like FALLOW_SCOPE_CHANGED_SINCE from GITHUB_ENV" "exit $MG_ENV_EXIT: $MG_ENV_OUT"
fi
assert_contains "$MG_ENV_OUT" "changed-since must not begin with '-'" \
  "analyze.sh reports option-like GITHUB_ENV changed-since error"

# A line break in this value would add an output of the analyze step.
MG_UNAVAILABLE_OUT=$(sc_run_analyze "$MG_WORK" INPUT_ROOT="." INPUT_COMMAND="dead-code" \
  FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE=$'false\nresults=injected')
MG_UNAVAILABLE_EXIT=$?
assert_eq_sc "$MG_UNAVAILABLE_EXIT" "2" \
  "analyze.sh rejects a tampered FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE"
assert_contains "$MG_UNAVAILABLE_OUT" "::error::Invalid FALLOW_SCOPE_CHANGED_FILES_UNAVAILABLE." \
  "analyze.sh names the tampered scope value"
assert_not_contains "$(cat "$MG_WORK.output" 2>/dev/null)" "results=injected" \
  "analyze.sh writes no output from a tampered scope value"

# A full checkout with a successful empty three-dot diff (for example
# changed-since: HEAD) preserves the empty scope, skips two-dot and API
# fallbacks, and emits no [shallow-clone] warning.
EMPTY_DIFF_WORK="$SC_TMP/empty-diff"
EMPTY_DIFF_BIN="$SC_TMP/empty-diff-bin"
EMPTY_DIFF_GH_LOG="$SC_TMP/empty-diff-gh.log"
mkdir -p "$EMPTY_DIFF_WORK/src" "$EMPTY_DIFF_BIN"
sc_git -C "$EMPTY_DIFF_WORK" init -q -b main
printf 'export const a = 1;\n' > "$EMPTY_DIFF_WORK/src/a.ts"
sc_git -C "$EMPTY_DIFF_WORK" add .
sc_git -C "$EMPTY_DIFF_WORK" commit -qm "base"

cat > "$EMPTY_DIFF_BIN/gh" <<SH
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "$EMPTY_DIFF_GH_LOG"
printf 'diff --git a/src/a.ts b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n'
exit 0
SH
chmod +x "$EMPTY_DIFF_BIN/gh"

EMPTY_DIFF_OUT=$(sc_run_scope "$EMPTY_DIFF_WORK" \
  PATH="$EMPTY_DIFF_BIN:$SC_BIN:$PATH" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_CHANGED_SINCE="HEAD" \
  INPUT_AUTO_CHANGED_SINCE="false" \
  PR_NUMBER="42" \
  GH_REPO="owner/repo" \
  GH_TOKEN="test")
assert_not_contains "$EMPTY_DIFF_OUT" "[shallow-clone]" \
  "scope: successful empty three-dot diff emits no shallow-clone warning"
if [ ! -s "$EMPTY_DIFF_GH_LOG" ]; then
  pass "scope: successful empty three-dot diff skips GitHub API fallback"
else
  fail "scope: successful empty three-dot diff skips GitHub API fallback" "gh calls: $(cat "$EMPTY_DIFF_GH_LOG")"
fi
assert_eq_sc "$(sc_env_value "$EMPTY_DIFF_WORK.env" FALLOW_DIFF_FILE)" "" \
  "scope: successful empty three-dot diff leaves FALLOW_DIFF_FILE empty"
if jq -e 'length == 0' "$EMPTY_DIFF_WORK.runner/fallow-scope/changed-files.json" >/dev/null 2>&1; then
  pass "scope: successful empty three-dot diff preserves empty changed-files list"
else
  fail "scope: successful empty three-dot diff preserves empty changed-files list" \
    "got: $(cat "$EMPTY_DIFF_WORK.runner/fallow-scope/changed-files.json" 2>/dev/null || echo absent)"
fi

# Without PR context, a successful empty three-dot diff must also emit no
# [shallow-clone] warning.
EMPTY_NO_PR_OUT=$(sc_run_scope "$EMPTY_DIFF_WORK" \
  INPUT_ROOT="." \
  INPUT_COMMAND="audit" \
  INPUT_CHANGED_SINCE="HEAD" \
  INPUT_AUTO_CHANGED_SINCE="false" \
  PR_NUMBER="" GH_REPO="" GH_TOKEN="")
assert_not_contains "$EMPTY_NO_PR_OUT" "[shallow-clone]" \
  "scope: successful empty three-dot diff without PR context emits no shallow-clone warning"

# A genuine shallow/unavailable diff where git fails and no API fallback
# succeeds must still emit the [shallow-clone] warning.
SHALLOW_DIFF_WORK="$SC_TMP/shallow-diff"
mkdir -p "$SHALLOW_DIFF_WORK"
SHALLOW_DIFF_OUT=$(sc_run_scope "$SHALLOW_DIFF_WORK" \
  PATH="$SC_TMP/fakegit:$SC_BIN:$PATH" \
  FAKE_GIT_FAIL_DIFF=1 \
  INPUT_ROOT="." \
  INPUT_COMMAND="health" \
  INPUT_CHANGED_SINCE="0000000000000000000000000000000000000000" \
  INPUT_AUTO_CHANGED_SINCE="false" \
  PR_NUMBER="" GH_REPO="" GH_TOKEN="")
assert_contains "$SHALLOW_DIFF_OUT" "warning [shallow-clone]: could not produce unified diff" \
  "scope: failing git diff without fallback still emits shallow-clone warning"

rm -rf "$SC_TMP"
[ "$SC_ERREXIT" = "1" ] && set -e
