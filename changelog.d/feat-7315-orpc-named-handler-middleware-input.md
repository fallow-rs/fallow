### Added

- **`fallow security` tracks named oRPC procedure handlers, oRPC middleware inputs, and standalone tRPC middleware.**
  Named module-scope callbacks passed to oRPC `.handler` and `.route` methods now emit source-backed `orpc.input` candidates for parameter-object and destructured `input` reads, while keeping `opts.context` and shadowed bindings silent.
  Inline and named callbacks passed to oRPC `.use` and `.middleware` record their second `input` parameter as `orpc.input`, and standalone `t.middleware` callbacks record `trpc.input` for parameter-object, destructured, and named callbacks.
  (Fixes [#7315](https://github.com/fallow-rs/fallow/issues/7315))
