#!/usr/bin/env bash
# Build the instrumented fallow-multicall. UNITS adds a codegen unit count,
# JOBS sets CARGO_BUILD_JOBS.
source .github/probe/lib.sh
if [ -n "${JOBS:-}" ]; then export CARGO_BUILD_JOBS="$JOBS"; fi
if [ "${CROSS:-}" = true ]; then
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
fi
mkdir -p target
extra=""
case "$TARGET" in
  *-apple-darwin) extra=", '-Clinker=${PWD}/.github/actions/pgo-train/link-keep-unused.sh'" ;;
esac
if [ -n "${UNITS:-}" ]; then extra="$extra, '-Ccodegen-units=$UNITS'"; fi
printf "[target.%s]\nrustflags = ['-Cprofile-generate=/tmp/pgo-raw', '-Clto=off', '-Clinker-plugin-lto=no'%s]\n" "$TARGET" "$extra" > target/pgo-generate.toml
cat target/pgo-generate.toml
step instrumented cargo build --release --locked --target "$TARGET" -p fallow-multicall --config target/pgo-generate.toml --timings
sums
