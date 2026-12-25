### Fixed

- **Astro, Remix, and React Router plugins now narrow convention entry points when the default convention is proven, and credit Markdown route modules.**
  - React Router (`flatRoutes()` from `@react-router/fs-routes`) and Remix 2 now include `.md` and `.mdx` route modules, and when the config proves default flat-routes conventions they treat only direct route files and subfolder `route.*` / `index.*` modules as entry points so unused helper files inside route folders are reported as `unused-file`.
  - Astro now recognizes all Markdown page extensions (`.md`, `.mdx`, `.markdown`, `.mdown`, `.mkdn`, `.mkd`, `.mdwn`), ignores `_`-prefixed pages when crediting frontmatter layouts, and when the config proves no integrations are configured it reports `_`-prefixed pages, `.tsx`/`.jsx` helpers in `src/pages/`, and unreferenced `src/layouts/*.astro` files as `unused-file`.
  - Projects with custom routes, integrations, or configs that cannot be statically proven keep the wide convention patterns. (Closes [#7366](https://github.com/fallow-rs/fallow/issues/7366))
