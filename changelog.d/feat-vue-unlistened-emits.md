### Added

- **`fallow dead-code` can report emitted Vue events that no reachable caller listens to.** Set `rules.absent-component-listener` to `warn` or `error` to enable this check.
  Each finding gives the event, its declaration, and the inspected callers. A missing handler in a caller is a frequent cause, so check the callers before you remove the event.
  Fallow must see every caller of the component. It skips public components, computed event names, and callers that can listen through an object, a dynamic argument, or a parent that can clone its slot content.
  `v-model`, `.sync` and `onEvent` props count as listeners. Fallow offers no automatic fix.
  The first run rebuilds the parse cache and the duplication cache.
  (Closes [#7912](https://github.com/fallow-rs/fallow/issues/7912))

### Fixed

- **`absent-component-prop` no longer reports a Vue prop that a caller supplies with `:="object"` or `v-bind.sync="object"`.** Fallow now treats both forms as `v-bind="object"`.
- **`absent-component-prop` no longer reports a Vue prop of a component that is the only child of a root `<Transition>`, `<KeepAlive>`, `<ClientOnly>` or `<template v-if>`.** Vue passes the attributes of the caller to that child, so Fallow treats its props as unknown.
