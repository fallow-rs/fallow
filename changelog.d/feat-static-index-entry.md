### Added

- **A root `index.html` is now an entry point of a static site with no other entry.** Before, a site with no package manifest and no config reported the scripts and stylesheets of its `index.html` as unused files. Now the default index fallback also takes a root `index.html`, so the files that it links stay reachable. The fallback runs only when the config, `package.json` and scripts declare no entry. (Closes [#6503](https://github.com/fallow-rs/fallow/issues/6503))
