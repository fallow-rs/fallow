### Fixed

- **Astro `srcDir` moves the pages, layouts, content, middleware and actions.**
  In a project with `srcDir: "./www"`, Fallow reported each file that Astro loads
  from `www` as unused. The plugin now looks in the configured directory. It also
  knows the request handler of Astro 7 (`src/fetch.*` and the `fetchFile`
  option).
  (Closes [#7220](https://github.com/fallow-rs/fallow/issues/7220))
- **Each SvelteKit `files` option moves its location.** Fallow reported param
  matchers, routes, hooks and the service worker as unused when `kit.files`
  moved them. It now reads each key of `kit.files`. It also reads `files` and
  `alias` in the `sveltekit(...)` call of the Vite config. SvelteKit 3 has only
  that form.
  (Closes [#7234](https://github.com/fallow-rs/fallow/issues/7234))
- **SvelteKit conventions are more exact.** An `index` file is now used for the
  hooks, params, env and instrumentation modules. An alias such as
  `"$ui/*": "shared/*"` now resolves. A file in a subdirectory of `src/params` is
  no longer an entry point, because SvelteKit reads only the direct children.
- **Remix `appDirectory` moves the app directory.** The plugin reads the option
  from `remix.config.*` and from the Vite plugin call. It also knows
  `remix.config.cjs`.
