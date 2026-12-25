### Added

- **`fallow security` recognizes tRPC procedure inputs accessed through a single parameter object.**
  Handlers passed to `.query`, `.mutation`, `.subscription`, and `.use` middleware that take a parameter object such as `(opts) => exec(opts.input.cmd)`, destructure `opts`, or pass a named module-scope callback now emit source-backed `trpc.input` candidates while keeping `opts.ctx` and shadowed bindings silent.
  (Refs [#7315](https://github.com/fallow-rs/fallow/issues/7315))
