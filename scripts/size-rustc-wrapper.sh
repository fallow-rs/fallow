#!/bin/sh
# Cargo runs this file as RUSTC_WRAPPER for the CLI size build.
#
# rustc generates different machine code when it compiles with full debug
# information. The size budgets include that difference, so each crate keeps
# debug = "full". The fat LTO step does not need the debug information, and it
# uses most of the build memory. This wrapper removes it from the LTO bitcode of
# each library after rustc wrote the file.
set -eu

"$@"

crate='' out='' suffix='' library='' lto=''
while [ "$#" -gt 0 ]; do
  case "$1" in
    --crate-name) crate=$2; shift ;;
    --out-dir) out=$2; shift ;;
    --crate-type) case "$2" in lib | rlib) library=1 ;; esac; shift ;;
    extra-filename=*) suffix=${1#*=} ;;
    linker-plugin-lto) lto=1 ;;
  esac
  shift
done
if [ -z "$library" ] || [ -z "$lto" ]; then exit 0; fi

rlib=$out/lib$crate$suffix.rlib
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
"$FALLOW_SIZE_LLVM_BIN/llvm-ar" x "$rlib"
for object in *.rcgu.o; do
  # A crate without code has no object.
  [ -e "$object" ] || continue
  "$FALLOW_SIZE_LLVM_BIN/opt" --strip-debug "$object" -o "$object.new"
  mv "$object.new" "$object"
  "$FALLOW_SIZE_LLVM_BIN/llvm-ar" r "$rlib" "$object"
done
