#!/bin/sh
# Check the spelling of the staged files. The CI `typos` job checks every file.
# The script writes the staged content to a temporary folder, so an edit that
# is not staged does not change the result. When a file that sets the rules is
# staged, it checks every file of the working tree, because a new rule can apply
# to a file that the commit does not change. hk.pkl calls this script.
# See docs/development/quality-gates.md#staged-content.
set -e

if ! command -v typos >/dev/null 2>&1; then
  exec sh scripts/hook-tool-hint.sh typos
fi

if ! git diff --cached --quiet -- _typos.toml typos.toml .typos.toml .gitignore mise.toml; then
  exec typos
fi

folder=$(mktemp -d "${TMPDIR:-/tmp}/fallow-typos-XXXXXX")
trap 'rm -rf "$folder"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir "$folder/tree"
git diff --cached --name-only -z --no-renames --diff-filter=ACMT >"$folder/list"
git checkout-index -z --stdin --prefix="$folder/tree/" <"$folder/list"
# typos reads its config here. A mise shim reads the tool version from mise.toml.
git checkout-index --prefix="$folder/tree/" -- _typos.toml mise.toml
# .gitignore makes typos check .claude and .codex, which are hidden folders.
# Outside a repository, typos reads only the name .ignore.
git show :.gitignore >"$folder/tree/.ignore"

cd "$folder/tree"
MISE_TRUSTED_CONFIG_PATHS="$folder/tree" typos
