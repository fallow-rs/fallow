#!/usr/bin/env bash
#
# Linker for the instrumented macOS build. It runs `cc` without the
# `-dead_strip` option that rustc adds.
#
# With `-dead_strip`, the Apple linker removes each unused function together
# with its profile record. A crate with `opt-level = "z"` shares its generic
# functions with the crates that use it, so it has many unused functions. The
# release build then reports each of them as a function without a record, and
# the profile match check cannot tell them from a real mismatch.
#
# `-Clink-dead-code` is not an alternative. It also changes which functions
# rustc generates, so functions of the release binary lose their record.

set -euo pipefail

args=()
found=false
for arg in "$@"; do
  if [ "$arg" = "-Wl,-dead_strip" ]; then
    found=true
  else
    args+=("$arg")
  fi
done
# A new rustc can write the option in another form or in a response file. The
# linker would then remove the records again.
if [ "$found" = false ]; then
  echo "link-keep-unused: rustc did not pass -Wl,-dead_strip as an argument" >&2
  exit 1
fi
exec cc "${args[@]}"
