### Fixed

- **A same-origin path helper with a `try` block or an `href()` fallback is no longer an open-redirect candidate.** The helper can now hold the `new URL(value, origin)` parse, the same-origin check and the path return in a `try` block. That `try` block must be the last statement of the helper. Its `catch` block must return a fixed path or throw, and the `try` statement must have no `finally` block. A fixed path is now also a call of `href` from `react-router` or `react-router-dom` with one string-literal argument, or a `const` bound to such a call. A `catch` block that returns the value or text built from it, a `let` URL that the code reads after the `try` block, and an `href()` call with a params argument or a non-literal path stay candidates. The extraction cache is rebuilt once.
  (Closes [#5714](https://github.com/fallow-rs/fallow/issues/5714))
  Thanks [@cr101](https://github.com/cr101) for the report.
