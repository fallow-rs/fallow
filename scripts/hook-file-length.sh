#!/bin/sh
# Stop a .mjs or .ts file over 2000 lines from growing. `fallow audit` compares
# the working tree with a base ref and fails on a long file that is new or that
# grew by 5 lines or more. hk.pkl and scripts/verify-repo.mjs call this script.
# See docs/development/quality-gates.md#file-size.
#
# Usage: sh scripts/hook-file-length.sh <base-ref>...
# The script uses the first ref that exists. When no ref exists, or when no
# usable fallow binary exists, it prints a note and skips, because CI still
# checks it.
set -e

# hk passes GIT_DIR and GIT_WORK_TREE to each step, and git passes
# GIT_INDEX_FILE to a pre-commit hook. fallow audit runs git, so clear them.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE

skip() {
  echo "file-length: $1; skipping the .mjs and .ts file-length check (CI still checks it). Run: cargo build --bin fallow" >&2
  sh "${0%/*}/hook-not-run.sh" || :
  exit 0
}

# Set `fallow` to a usable binary, or skip the check.
find_fallow() {
  # Prefer the binary of this checkout. An installed fallow is the fallback, but
  # only with the major version of this repository, because another major version
  # can reject the config files of this repository.
  fallow="${CARGO_TARGET_DIR:-target}/debug/fallow"
  if [ ! -x "$fallow" ]; then
    command -v fallow >/dev/null 2>&1 || skip "no fallow binary"
    needed=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([0-9]*\)\..*/\1/p' Cargo.toml)
    installed=$(fallow --version 2>/dev/null | sed -n 's/^fallow \([0-9][^ ]*\).*/\1/p' | head -n 1) || installed=
    if [ -z "$needed" ] || [ "${installed%%.*}" != "$needed" ]; then
      skip "the installed fallow has version ${installed:-unknown}, and this repository needs version ${needed:-unknown}.x"
    fi
    fallow=fallow
  fi
}

# `fallow audit` of version 4.0.1 or older reads the base files at the commit
# that `--base` names. When the base branch removed lines from a long file
# after the branch started, a small edit on the branch then looks like growth.
# The merge base holds the files that the branch started from, so the script
# compares with it. CI compares the merge commit of the pull request with the
# base branch, and that merge commit holds the change of the base branch too.
for base in "$@"; do
  if git rev-parse --verify --quiet "${base}^{commit}" >/dev/null 2>&1; then
    merge_base=$(git merge-base HEAD "$base" 2>/dev/null) || merge_base=$base
    # Most changes have no long file, and the audit takes some seconds. When the
    # list cannot be made, the audit runs.
    if long=$(node "${0%/*}/changed-long-files.mjs" "$merge_base" 2>/dev/null) && [ -z "$long" ]; then
      exit 0
    fi
    find_fallow
    exec "$fallow" audit --config scripts/fallow-file-length.json --base "$merge_base" --no-css --quiet
  fi
done

echo "file-length: no ref of '$*' exists; skipping the .mjs and .ts file-length check (CI still checks it)." >&2
sh "${0%/*}/hook-not-run.sh" || :
exit 0
