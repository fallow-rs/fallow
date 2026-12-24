### Fixed

- **SvelteKit and webpack aliases with `/*` now resolve.** Fallow did not match
  a `kit.alias` entry such as `'$content/*': '.velite/*'`, or a webpack
  `resolve.alias` entry such as `'@app/*': path.resolve(__dirname, 'src/*')`.
  An import through the alias gave `unresolved-import` or `unlisted-dependency`,
  and its target gave `unused-file`. When the alias points at a git-ignored
  generated folder that does not exist yet, the import now gives no finding, the
  same as a relative import. A missing file in a folder that git does not ignore
  is still reported.
  (Closes [#7233](https://github.com/fallow-rs/fallow/issues/7233))
- **An alias to the project root now resolves.** Fallow ignored an entry such as
  `'@': path.resolve(__dirname)` or `'@': '.'` in the config of Vite, Vitest,
  Jest, webpack, SvelteKit and dumi. Each import through the alias gave
  `unresolved-import` or `unlisted-dependency`, and its target gave
  `unused-file`.
- **Fallow now reads the aliases of Rspack and Rsbuild.** It reads
  `resolve.alias` in both configs, and `source.alias` in the config of Rsbuild.
