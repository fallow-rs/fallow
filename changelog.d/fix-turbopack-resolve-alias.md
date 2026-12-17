### Fixed

- **The bundler alias readers read more alias forms.** The shared alias reader now reads both branches of a conditional expression (`? :`) in Next.js, Vite, Vitest and webpack configs. The Vite and webpack alias readers now keep a target outside a workspace package, such as `../../shared/shim.ts`. (Closes [#6558](https://github.com/fallow-rs/fallow/issues/6558))
