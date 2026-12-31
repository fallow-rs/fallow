### Fixed

- Save and reuse `plugin-script-cache.bin` when packages resolve through pnpm's global virtual store or Bun's global store, while recording canonical targets for invalidation and keeping all other escaping symlinks refused.
