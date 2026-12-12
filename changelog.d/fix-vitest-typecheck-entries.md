### Fixed

- **Treat Vitest type test files as entry points.** A Vitest config with `test.typecheck.enabled: true` runs type test files such as `createQuery.test-d.ts`. Fallow reported these files as unused. The Vitest plugin now makes the default type test include, `**/*.{test,spec}-d.?(c|m)[jt]s?(x)`, an entry pattern when `typecheck.enabled` is true. A configured `test.typecheck.include` replaces that default and is an entry pattern also without `enabled`, because a script can pass `--typecheck`. (Closes [#6266](https://github.com/fallow-rs/fallow/issues/6266))
