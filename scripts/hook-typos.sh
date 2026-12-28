#!/bin/sh
# Check the spelling of the staged files. The CI `typos` job checks every file.
# The script writes the staged content to a temporary folder, so an edit that
# is not staged does not change the result. When a file that sets the rules is
# staged, it also checks every file of the working tree, because a new rule can
# apply to a file that the commit does not change. hk.pkl calls this script.
# See docs/development/quality-gates.md#staged-content.
set -e

if ! command -v typos >/dev/null 2>&1; then
  exec sh scripts/hook-tool-hint.sh typos
fi

rules=$(git diff --cached --name-only --no-renames -- _typos.toml typos.toml .typos.toml '*.gitignore' mise.toml)
[ -z "$rules" ] || typos

folder=$(mktemp -d "${TMPDIR:-/tmp}/fallow-typos-XXXXXX")
folder=$(cd "$folder" && pwd)
trap 'rm -rf "$folder"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

# typos reads .gitignore files only below a folder with .git.
mkdir -p "$folder/tree/.git"
git diff --cached --name-only -z --no-renames --diff-filter=ACMT >"$folder/list"
# typos reads its config here. A mise shim reads the tool version from mise.toml.
git ls-files -z -- _typos.toml '*.gitignore' mise.toml >>"$folder/list"
git checkout-index -f -z --stdin --prefix="$folder/tree/" <"$folder/list"

cd "$folder/tree"
MISE_TRUSTED_CONFIG_PATHS="$folder/tree" typos
