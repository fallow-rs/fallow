### Fixed

- **TypeScript plugin seeds compiler-selected type tests as entry points.**
  `tsc -p` now seeds named private type-test packages such as `dts-test`.
  Root no-emit test configs such as `tsconfig.test.json` now seed dedicated
  type-test directories such as `test/types/**/*`. Bare `tsc --noEmit` scripts
  now seed included `.test-d.ts` and `.test-d.tsx` files without exempting
  ordinary source files or production scans. The first run rebuilds the graph
  cache.
