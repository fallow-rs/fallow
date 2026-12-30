### Fixed

- **`absent-component-prop` now reads callers that load a React component with `require('./Badge')` or `import Parts = require('./Badge')`.** A prop that only such a caller supplies no longer gives a false finding. This also applies to destructured, renamed, and re-exported bindings.
  (Closes [#7974](https://github.com/fallow-rs/fallow/issues/7974))
