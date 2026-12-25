### Fixed

- **`duplicate-export` no longer reports the props of Svelte components.** An `export let`, `export const` or `export function` in the instance script declares a prop or a member of the component instance, so no other file can import it. Two components with a prop of the same name gave a finding. Fallow still reports two exports of the same name from `<script context="module">` or `<script module>`. The parse cache version changes, so the first run after the upgrade parses all files again. (Closes [#7375](https://github.com/fallow-rs/fallow/issues/7375))
