### Changed

- **Vue `absent-component-prop` now checks independent optional props alongside `defineModel`.** Components that use statically named or unnamed `defineModel` calls no longer skip unrelated optional props from `defineProps`. Props that overlap a model name or modifiers prop, non-literal `defineModel` first arguments, `defineExpose`, `v-bind="$attrs"`, rest-destructured props, and caller prop spreads stay skipped. (Closes [#7906](https://github.com/fallow-rs/fallow/issues/7906))
