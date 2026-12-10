### Fixed

- **Read head rule packs during the base pass of `fallow audit --base`.** The base pass loads the head config file, so it now reads `rulePacks` files from the head root instead of the base worktree. Renaming or adding a rule pack in a change no longer exits with code 2. The base snapshot cache key now hashes the content of each head rule pack, so editing a rule pack invalidates cached base snapshots. ([#6092](https://github.com/fallow-rs/fallow/issues/6092))
