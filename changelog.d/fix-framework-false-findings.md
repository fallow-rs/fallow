### Fixed

- **MDX routes of Remix and React Router are entry points.** Fallow reported a
  route such as `app/routes/docs/route.mdx` as unused, and also each component
  that only this route imports. It now knows the `.mdx` files that Remix and
  `flatRoutes()` of React Router load. An `.mdx` file that they do not load is
  still an unused file, for example a file in `ignoredRouteFiles`.
  (Refs [#7319](https://github.com/fallow-rs/fallow/issues/7319),
  [#7366](https://github.com/fallow-rs/fallow/issues/7366))
- **Fallow reads more forms of `flatRoutes()` in the route config of React
  Router.** It reported each route in a custom `rootDirectory` as unused when the
  call had `await`, another import name, or options from a constant.
- **The Vite `root` option moves the app of Remix.** Fallow looked for the routes
  next to the Vite config and reported the real routes as unused.
- **Astro components can each export a `Props` type.** Astro reads this type from
  each component, so it is no longer a duplicate export.
- **An Astro, SvelteKit or Remix app below the package directory has its entry
  points.** Fallow found the config of such an app, but it reported the pages and
  routes as unused.
