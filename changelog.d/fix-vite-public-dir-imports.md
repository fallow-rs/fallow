### Fixed

- **Imports of public files resolve in Astro and Vite projects.** Fallow
  reported `import icon from "/icon.svg?url"` as unresolved when the file is
  `public/icon.svg`. It now also looks in the public directory, or in the one
  that `publicDir` names, as Vite does. SvelteKit projects use `static`. An
  import of a missing file stays a finding. So does an import that Vite or Astro
  refuses, such as a script without `?url`.
  (Closes [#8047](https://github.com/fallow-rs/fallow/issues/8047))
