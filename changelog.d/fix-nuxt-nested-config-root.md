### Fixed

- **A nested Nuxt app uses its own directory for the paths of its config.**
  When the root of a repository also uses Nuxt, `docs/nuxt.config.ts` with
  `css: ['~/assets/css/main.css']` pointed to the root app. Fallow then reported
  the CSS file of the nested app as unused. The `srcDir` of a nested app or a
  local layer also changed the `~/` alias of the root app. Each app and each
  layer now has its own directories and aliases.
  (Closes [#7215](https://github.com/fallow-rs/fallow/issues/7215))
- **Two packages can use the same path alias when their framework is also
  installed at the root.** With SvelteKit or Astro at the root, the alias of one
  package replaced the alias of the other package. Fallow then reported used
  files as unused.
