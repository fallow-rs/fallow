### Fixed

- **Tailwind `@config` and `@reference` directives credit loaded files.**
  Fallow now extracts `@config` as a build-time script import and `@reference`
  as a stylesheet import in CSS files and component `<style>` blocks, so
  referenced files are not reported as unused and missing targets report
  `unresolved-import`.
  (Closes [#7323](https://github.com/fallow-rs/fallow/issues/7323))
