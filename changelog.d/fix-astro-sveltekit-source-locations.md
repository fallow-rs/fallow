### Fixed

- **Astro `srcDir` moves the pages, layouts, content, middleware and actions.**
  In a project with `srcDir: "./www"`, Fallow reported each file that Astro loads
  from `www` as unused. The plugin now looks in the configured directory. It also
  knows the Astro 7 request handler `src/fetch.*` and the `fetchFile` option.
  (Closes [#7220](https://github.com/fallow-rs/fallow/issues/7220))
- **Each SvelteKit `files` option moves its location.** Fallow reported param
  matchers, routes, hooks, the service worker and the HTML templates as unused
  when `kit.files` moved them. It now reads each key of `kit.files`, and `files`
  and `alias` in the `sveltekit(...)` call of the Vite config, which SvelteKit 3
  uses. `src/error.html` and `index` files of hooks and params are also used.
  (Closes [#7234](https://github.com/fallow-rs/fallow/issues/7234))
- **Remix `appDirectory` moves the app directory.** The plugin reads the option
  from `remix.config` and from the Vite plugin call.
