### Performance

- **A cold `fallow dead-code` run is faster in a monorepo with many Astro
  packages.** The Astro plugin expanded a glob for Markdown pages in each
  package. It now does this only for a package that can have such a page.
- **Config file discovery does less work for each workspace.** Without
  `--production`, it looks up the files of a workspace root one time, not one
  time for each config pattern.
