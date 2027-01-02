#!/usr/bin/env bash
# Print the highest glibc version that each binary of the leg needs.
set -euo pipefail
ldd --version | head -n1
for bin in fallow-multicall fallow-lsp fallow-mcp fallow-similar-code; do
  file="target/$TARGET/release/$bin"
  [ -f "$file" ] || continue
  floor="$(readelf --version-info "$file" | sed -n 's/.*Name: GLIBC_\([0-9.]*\).*/\1/p' | sort -Vu | tail -n1)"
  echo "$bin GLIBC_$floor"
  readelf -d "$file" | grep NEEDED
done | tee probe-out/glibc.txt
