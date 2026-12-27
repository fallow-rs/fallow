#!/bin/sh
# Run a command in the pre-push hook, except for a push of tags only on commits
# that the main branch already has. CI checked those commits on their pull
# request, and a release must publish its GitHub Release soon after the tag.
# hk.pkl calls this script. See docs/development/quality-gates.md#hook-parity.
#
# Usage: sh scripts/hook-unless-tag-push.sh <main-ref>... -- <command>...
# Stdin holds the lines that git gives to a pre-push hook:
#   <local ref> <local sha> <remote ref> <remote sha>
# Without a line, for example in `hk run pre-push`, the command runs.
set -e

main_refs=
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
  main_refs="$main_refs $1"
  shift
done
if [ "$#" -lt 2 ]; then
  echo "usage: hook-unless-tag-push.sh <main-ref>... -- <command>..." >&2
  exit 2
fi
shift

# hk passes GIT_DIR and GIT_WORK_TREE to each step. The subshell clears them
# for git only, so the command keeps the environment that hk gives it.
on_main() (
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
  for ref in $main_refs; do
    if git merge-base --is-ancestor "$1^{commit}" "$ref" 2>/dev/null; then
      exit 0
    fi
  done
  exit 1
)

tags=0
other=0
while read -r _local_ref local_sha remote_ref _remote_sha; do
  [ -n "$local_sha" ] || continue
  case "$remote_ref" in
    refs/tags/*)
      if on_main "$local_sha"; then tags=1; else other=1; fi
      ;;
    *) other=1 ;;
  esac
done

if [ "$tags" -eq 1 ] && [ "$other" -eq 0 ]; then
  echo "pre-push: only tags on commits of the main branch; skipping: $*" >&2
  sh "${0%/*}/hook-not-run.sh" || :
  exit 0
fi

exec "$@" </dev/null
