### Fixed

- **Docusaurus site-root imports in `.md` files now resolve.** Fallow resolved
  root-relative imports such as `/docs/partials/_n.md` from the site directory
  only in `.mdx` files. Docusaurus compiles `.md` files as MDX as well, so
  valid imports in `.md` pages were reported as unresolved. Root-relative page
  resolution now treats `.md` importers the same as `.mdx` importers.
  (Closes [#8040](https://github.com/fallow-rs/fallow/issues/8040))
