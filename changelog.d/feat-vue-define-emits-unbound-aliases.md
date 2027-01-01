### Changed

- **`unused-component-emit` now checks a Vue `defineEmits` call without a binding and with a local type.** The rule reads the events of `defineEmits<{ reset: [] }>()` and `defineEmits(['reset'])` when no variable holds the result. It also reads a type alias or an interface of the same `<script setup>` block, one function type, and the runtime object form. A template `$emit('reset')` call marks the event as used. An imported, generic, merged or composed type, a computed event name and a spread stay skipped. (Closes [#7913](https://github.com/fallow-rs/fallow/issues/7913))

### Fixed

- **`unused-component-emit` no longer reports an event that a Vue component can emit in an indirect way.** The rule now skips a component that passes `emit` or `$emit` as a value in the template, such as `:emit="emit"`. It also skips a component that calls `getCurrentInstance()`, binds the Vue 2 `$listeners` object, loads its template from another file, adds a mixin with `defineOptions`, or emits from the options object of a second `<script>` block. A `useVModel` ref with a custom `eventName` now marks that event as used.
