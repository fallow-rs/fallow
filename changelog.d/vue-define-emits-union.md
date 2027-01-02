### Fixed

- **`unused-component-emit` and `absent-component-listener` now read a union of event names in Vue `defineEmits`.** The scan reads `defineEmits<(e: "reset" | "save") => void>()`, call signatures, and type aliases in the same script block. Before, these forms gave no findings. When more than one overload names the same event, Fallow reports that event once. The parse cache version is now `4117`, so the first run after the upgrade is a cold run. (Closes [#8223](https://github.com/fallow-rs/fallow/issues/8223))
