### Fixed

- **A Nuxt module can build its runtime directory from a file URL in one
  expression.** Fallow now follows
  `resolve(fileURLToPath(new URL('./runtime', import.meta.url)), 'plugin')`,
  and a directory URL that ends with `/`. Before, the runtime files gave a
  false `unused-file`.
  (Closes [#7378](https://github.com/fallow-rs/fallow/issues/7378))
