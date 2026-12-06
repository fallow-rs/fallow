### Fixed

- **Mintlify plugin no longer reports auto-loaded `.css` stylesheets inside the docs content directory as unused files.** Mintlify automatically includes `.css` files under the directory holding `docs.json` or `mint.json` on every page without explicit imports; the plugin's scoped content glob now covers `{md,mdx,css}`.
