### Fixed

- **Fallow reports unused files in the Astro pages and layouts directories.** A
  file in `src/pages` that Astro does not route had no finding: a name that starts
  with `_`, or an extension such as `.tsx` or `.mjs`. An unused layout in
  `src/layouts` also had no finding. Each of these files is now an unused file,
  unless another file imports it or a Markdown file names it as its `layout`.
  When the Astro config can load such a file by name, the directory stays used.
  (Closes [#7319](https://github.com/fallow-rs/fallow/issues/7319))
- **Fallow reports unused files in the route folders of Remix 2.** Only a file
  directly in `app/routes`, and the `route` or `index` file of a route folder, is
  now an entry point. A project with custom routes, a preset, `routes.ts` or
  Remix 1 keeps the previous behavior.
- **Markdown routes of Remix are entry points.** Fallow reported a component as
  unused when only a route such as `route.mdx` imported it.
- **Astro components can each export `Props`.** Astro reads this type from each
  component, so it is no longer a duplicate export.
- **An Astro or Remix app below the package directory has its entry points.**
  Fallow found the config of such an app, but it reported the pages, routes and
  their exports as unused.
