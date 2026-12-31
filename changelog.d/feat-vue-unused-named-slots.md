### Added

- **`fallow dead-code` can report named Vue slots that no reachable caller fills.** Set `rules.absent-component-slot` to `warn` or `error` to enable this check.
  Each finding lists every `<slot>` tag of the name, whether the tag has fallback content, and the inspected callers.
  Fallow must see every caller of the component. It skips public components, dynamic slot names, components that pass on all of their slots, and components that code uses outside a template.
  Keep the fallback content when you remove a slot. Fallow offers no automatic fix.
  The first run rebuilds the parse cache and the duplication cache.
  (Closes [#7911](https://github.com/fallow-rs/fallow/issues/7911))

### Fixed

- **`absent-component-prop` no longer reports a Vue prop that a caller supplies in a Pug template, in a `<template src>` file, or through `resolveComponent`.** Fallow cannot read the first two, so it now skips the Vue components of such a project.
- **`absent-component-prop` no longer counts a tag that Vue does not render as a component.** A native `<dialog>` is not a caller of an imported `Dialog` component, and a tag in `v-pre` is not a caller. A component that renders itself by its `name` option is now an unknown caller.
