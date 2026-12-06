### Fixed

- **The Mintlify plugin no longer reports a `.css` file in the docs content directory as an unused file.** Mintlify adds each `.css` file of the directory that holds `docs.json` or `mint.json` to every page. No page imports these files. Before, the plugin kept only `.md` and `.mdx` files of that directory, so a site stylesheet such as `custom.css` was an unused file. Now the plugin also keeps the `.css` files of that directory. A `*.module.css` file is a CSS Module that a component imports, so fallow still reports its unused classes. A `.css` file outside that directory stays under normal analysis.
  Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the patch in [#5908](https://github.com/fallow-rs/fallow/pull/5908).
