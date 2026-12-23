#!/usr/bin/env bash
# Tests of the config change rule in action/scripts/scope.sh with a real
# `fallow` on the PATH. The GitLab template holds a copy of this rule, and
# ci/tests/run.sh compares the two. The script also runs on Windows in Git Bash.
set -euo pipefail

# shellcheck source=../scripts/scope.sh
. "$(dirname "$0")/../scripts/scope.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0
links=true
# Extra commands for the files at the base of the next cases.
setup=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) links=false ;; esac

test_git() {
  git -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false -c core.autocrlf=false \
    -c core.hooksPath=/dev/null -c protocol.file.allow=always "$@"
}

commit_all() {
  test_git add -A && test_git commit -q --allow-empty -m "$1"
}

test_git init -q "$work/shared"
(cd "$work/shared" && echo '{}' > base.json && commit_all first)

# The root config loads each kind of file: a chain of two files, a workspace
# package, a submodule and, on a system with links, a file behind two links.
create_project() {
  cd "$work"
  rm -rf project
  mkdir -p "$work/project/config/v1" "$work/project/config/v2" "$work/project/pkg/app" "$work/project/preset" \
    "$work/project/node_modules/@acme"
  cd "$work/project"
  test_git init -q
  test_git submodule --quiet add "$work/shared" shared
  echo '/node_modules' > .gitignore
  echo '{"extends":"./leaf.json"}' > config/base.json
  echo '{}' > config/leaf.json
  echo '{}' > config/other.json
  # Git deletes an empty directory, and pkg/app must stay a valid root.
  echo '' > pkg/app/index.js
  echo '{"extends":"../config/leaf.json"}' > pkg/own.json
  echo '{"extends":"../config/leaf.json"}' > pkg/-own.json
  echo '{"extends":"./missing.json"}' > pkg/broken.json
  echo '{"name":"@acme/preset"}' > preset/package.json
  echo '{}' > preset/.fallowrc.json
  echo '' > preset/fallow.toml
  local extends='"./config/base.json","./shared/base.json"'
  if [ "$links" = true ]; then
    ln -s ../../preset node_modules/@acme/preset
    echo '{}' > config/v1/linked.json
    echo '{}' > config/v2/real.json
    ln -s real.json config/v2/linked.json
    ln -s v1 config/current
    extends="$extends,\"npm:@acme/preset\",\"./config/current/linked.json\""
  fi
  echo "{\"extends\":[$extends]}" > .fallowrc.json
  eval "$setup"
  commit_all base
}

# Arguments: <name> <expected file> <change> <root> <config>. The expected file
# `error` is a failed command. Each case runs with the base commit, and with the
# list that the GitHub API gives when Git cannot read the base.
check() {
  local name=$1 expected=$2 change=$3 root=${4:-.} config=${5:-} list mode base actual
  create_project
  eval "$change"
  commit_all change
  list=$(git diff --no-renames --name-only -z HEAD~1 HEAD | jq -Rs 'split("\u0000") | map(select(length > 0))')
  read_run_args
  for mode in git api; do
    base=HEAD~1
    [ "$mode" = git ] || base=0000000000000000000000000000000000000001
    changed_fallow_config "$base" "$root" "$config" "$list"
    actual=$CHANGED_CONFIG
    [ -z "$CONFIG_FILES_ERROR" ] || actual=error
    if [ "$actual" = "$expected" ]; then
      echo "  PASS: $name ($mode)"
    else
      echo "  FAIL: $name ($mode): expected '$expected', got '$actual' $CONFIG_FILES_ERROR"
      failures=$((failures + 1))
    fi
  done
}

leaf='echo "{\"rules\":{}}" > config/leaf.json'
check "a file in no chain" "" 'echo "{\"rules\":{}}" > config/other.json'
check "the last file of a chain" config/leaf.json "$leaf"
check "the last file of a chain, from a root in the project" config/leaf.json "$leaf" pkg/app
check "a file of an explicit config" config/leaf.json "$leaf" . pkg/own.json
check "a file of an explicit config with an absolute path" config/leaf.json "$leaf" . "$work/project/pkg/own.json"
check "a config with special characters" 'pkg/a [b].json' 'echo "{}" > "pkg/a [b].json"' . 'pkg/a [b].json'
check "a config that an explicit config hides" "" 'echo "{}" > .fallowrc.json' . pkg/own.json
check "a config outside the repository" "" 'echo "{}" > .fallowrc.json' . "$work/shared/base.json"
check "a config above the root" .fallowrc.json 'echo "{}" > .fallowrc.json' pkg/app
check "a config of another directory" "" 'echo "{}" > preset/.fallowrc.jsonc' pkg/app
check "a config name of lower precedence" "" 'echo "" > fallow.toml'
check "a new config near the root" pkg/app/.fallow.toml 'echo "" > pkg/app/.fallow.toml' pkg/app
check "a renamed config" .fallowrc.json 'git mv .fallowrc.json old.json' pkg/app
setup='echo "" > pkg/app/fallow.toml'
check "a config that a nearer config hides" "" 'echo "{}" > .fallowrc.json' pkg/app
check "a deleted config near the root" pkg/app/fallow.toml 'git rm -q pkg/app/fallow.toml' pkg/app
setup=""
check "a renamed file of a chain" config/base.json \
  'git mv config/leaf.json config/new.json; echo "{\"extends\":\"./new.json\"}" > config/base.json'
check "a deleted file of a chain" error 'git rm -q config/leaf.json'
check "a config that does not load" error 'echo x > a.txt' . pkg/broken.json
check "a submodule with a file of a chain" shared/base.json \
  '(cd shared && echo "{\"rules\":{}}" > base.json && commit_all change)'
(
  create_project
  cd pkg
  echo '{}' > ../config/leaf.json
  read_run_args
  changed_fallow_config HEAD . -own.json ""
  [ -z "$CHANGED_CONFIG$CONFIG_FILES_ERROR" ]
) || { echo "  FAIL: a config name that starts with a dash"; failures=$((failures + 1)); }
if [ "$links" = true ]; then
  check "a retargeted link of a directory" config/current 'ln -sfn v2 config/current'
  check "a target of a link" config/v1/linked.json 'echo "{\"rules\":{}}" > config/v1/linked.json'
  check "a config of a workspace package" preset/.fallowrc.json 'echo "{\"rules\":{}}" > preset/.fallowrc.json'
  check "a deleted config of a workspace package" preset/.fallowrc.json 'git rm -q preset/.fallowrc.json'
  check "a link before two dots" config/own.json 'echo "{}" > config/own.json' . config/current/../own.json
  setup='mkdir preset/dist; echo "{\"exports\":\"./dist/a.json\"}" > preset/package.json; echo "{}" > preset/dist/a.json'
  check "a deleted file that a workspace package selects" preset/dist/a.json 'git rm -q preset/dist/a.json'
  setup=""
  check "a workspace package that selects another config" preset/package.json \
    'echo "{\"name\":\"@acme/preset\",\"main\":\"fallow.toml\"}" > preset/package.json'
else
  check "a file of an explicit config with a Windows path" config/leaf.json "$leaf" . \
    "$(cygpath -w "$work/project/pkg/own.json")"
fi

[ "$failures" = 0 ]
