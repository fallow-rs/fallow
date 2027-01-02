#!/usr/bin/env bash
# Add a 16 GiB swap file next to the workspace, outside the overlay file system
# of a container.
set -euo pipefail
sudo=""
if command -v sudo >/dev/null 2>&1; then sudo=sudo; fi
file="$(dirname "$GITHUB_WORKSPACE")/swap-probe"
df -h "$(dirname "$file")"
$sudo fallocate -l 16G "$file"
$sudo chmod 600 "$file"
$sudo mkswap "$file"
$sudo swapon "$file"
cat /proc/swaps
