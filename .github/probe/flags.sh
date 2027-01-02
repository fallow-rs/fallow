#!/usr/bin/env bash
# Write target/pgo-profile/pgo.toml as the build job of release.yml does.
set -euo pipefail
dir="${GITHUB_WORKSPACE}/target/pgo-profile"
if command -v cygpath >/dev/null 2>&1; then dir="$(cygpath -m "$dir")"; fi
mkdir -p "$dir"
if [ ! -s "$dir/fallow.profdata" ]; then
  echo "# No PGO profile." > "$dir/pgo.toml"
  exit 0
fi
if command -v sha256sum >/dev/null 2>&1; then
  digest="$(sha256sum "$dir/fallow.profdata" | cut -c1-16)"
else
  digest="$(shasum -a 256 "$dir/fallow.profdata" | cut -c1-16)"
fi
profile="$dir/fallow-${digest}.profdata"
mv "$dir/fallow.profdata" "$profile"
printf "[target.%s]\nrustflags = ['-Cprofile-use=%s', '-Cllvm-args=-pgo-warn-missing-function']\n" "$TARGET" "$profile" > "$dir/pgo.toml"
cat "$dir/pgo.toml"
echo "PGO_PROFILE=$profile" >> "$GITHUB_ENV"
