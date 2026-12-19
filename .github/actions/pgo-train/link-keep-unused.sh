#!/usr/bin/env bash
#
# Linker for the instrumented macOS build. It runs `cc` without the
# `-dead_strip` option that rustc adds.
#
# With `-dead_strip`, the Apple linker removes each unused function together
# with its profile record. A crate with `opt-level = "z"` shares its generic
# functions with the crates that use it, so it has many unused functions. The
# release build then reports each of them as a function without a record, and
# the profile match check cannot tell them from a real mismatch. The linkers
# of the other targets keep these records.
#
# `-Clink-dead-code` is not an alternative. It also changes which functions
# rustc generates, so functions of the release binary lose their record.

set -euo pipefail

args=()
for arg in "$@"; do
  if [ "$arg" != "-Wl,-dead_strip" ]; then
    args+=("$arg")
  fi
done
exec cc "${args[@]}"
