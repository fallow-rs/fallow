### Fixed

- **Type-aware analysis reads dependency types in a pnpm global virtual store.**
  With `enableGlobalVirtualStore: true`, the type checker now reads the
  declaration files of a store that the `node_modules` of the project links
  to. Results that depend on these types are no longer incomplete. With pnpm 10
  and 11, a direct call of `node_modules/.bin/fallow` now also finds
  `fallow-type-aware` and `fallow-similar-code` in the same store. With pnpm 12,
  that direct call still does not find them. Use `pnpm exec fallow` there.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
