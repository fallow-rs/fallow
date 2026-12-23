### Fixed

- **`duplicate-export` no longer reports the props of Svelte components.** A Svelte 3 or 4 component declares a prop with `export let title`. Fallow read the prop as a module export, so two components with a prop of the same name gave a finding. The rule now leaves out each value that the instance script exports, because no other file can import it. It still reports a name that the module scripts of two components export. (Closes [#7375](https://github.com/fallow-rs/fallow/issues/7375))
