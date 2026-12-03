### Fixed

- **Vite+ 1.9 `vp run` flags and `lazyPlugins(...)` configs**: `vp run` and `vpr` script analysis now skips `--remote-cache`, `--log`, `--dry-run`, `--json`, `--fail-if-no-match`, `--ignore-depends-on`, `-vv`, and `-F=<filter>` before reading the target task name. Vite plugin option readers now unwrap `lazyPlugins(...)` callbacks imported from `vite-plus`, including nullish fallbacks, spread elements, and `await import(...)` bindings inside async callbacks. Babel, SWC, React Compiler, Vuetify, and `vite-plugin-pages` options inside `lazyPlugins(...)` stay credited.
