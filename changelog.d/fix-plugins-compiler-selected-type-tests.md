### Fixed

- **TypeScript plugin seeds compiler-selected type tests as entry points.**
  `tsc -p` now seeds private nested type-test packages without runtime entry
  points, such as `dts-test`. Root no-emit test configs such as
  `tsconfig.test.json` (including CLI `--noEmit` overrides) now seed dedicated
  type-test directories such as `test/types/**/*`, while still rejecting
  runtime or public package manifests. Bare `tsc --noEmit` scripts now seed
  included `.test-d.ts` and `.test-d.tsx` files without exempting ordinary
  source files, informational commands, or production scans. The first run
  rebuilds the graph cache.
