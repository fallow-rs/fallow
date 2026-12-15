### Changed

- **React hook calls and prop counts no longer add weight to cognitive complexity.** `FunctionComplexity::cognitive` now measures control flow and nesting only, matching `jsx-depth`, which was already descriptive. `react_hook_count`, `react_hook_profile`, and `react_prop_count` remain descriptive fields. The `hook-density` and `prop-count` contribution kinds remain in the schema for compatibility. Cognitive complexity scores only stay equal or go down, so React complexity findings can disappear. A saved health baseline can keep entries that no longer match until you refresh or prune it. `HEALTH_SCORE_FORMULA_VERSION` bumps from `3` to `4` to reset score trend comparisons. Parse `CACHE_VERSION` bumps from `555` to `556`, and `AUDIT_BASE_SNAPSHOT_CACHE_VERSION` bumps from `35` to `36`. (Closes [#6653](https://github.com/fallow-rs/fallow/issues/6653))

### Fixed

- **`react_hook_profile` no longer classifies built-in React and Preact hooks such as `useRef` as `custom`.** `useReducer` counts under `state`. `useLayoutEffect` and `useInsertionEffect` count under `effect` with literal dependency-array arity. Other built-in React and Preact hooks (including `useRef`, `useContext`, `useId`, transition, deferred, store, form, and error-boundary hooks) count under the optional `builtin` field, omitted when zero. (Refs [#6653](https://github.com/fallow-rs/fallow/issues/6653))
