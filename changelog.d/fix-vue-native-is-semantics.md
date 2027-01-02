### Fixed

- **An ordinary `is` attribute on a native element no longer hides component
  findings in Vue 3 projects.** `<button is="custom-button">` and
  `<button :is="kind">` render the native element in Vue 3, so
  `absent-component-prop`, `absent-component-slot` and
  `absent-component-listener` now keep the findings for the components that
  the same file imports. `is="vue:Notice"` still counts as a component. In a
  project with Vue 2, `@vue/compat` or an unknown Vue version, each of these
  tags still counts as a component.
  (Closes [#8227](https://github.com/fallow-rs/fallow/issues/8227))
