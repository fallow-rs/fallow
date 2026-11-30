### Added

- **`fallow security` reports an open-redirect candidate for `react-router-dom` and Remix 3 imports.** `react-router-dom` exports the same helpers as `react-router`. So the `react-router-open-redirect` category now also matches `redirect`, `redirectDocument` and `replace` from `react-router-dom` when the project declares `react-router-dom`. The new `remix-open-redirect` category (CWE-601) reports a non-literal target of Remix 3 `redirect` and `createRedirectResponse`. The callee must be the binding of an import from `remix/response/redirect` or `@remix-run/response/redirect`. The category is active when the project declares `remix` or `@remix-run/response`. Thanks to @cr101 for the report and the reproduction.
  (Closes [#5594](https://github.com/fallow-rs/fallow/issues/5594))
