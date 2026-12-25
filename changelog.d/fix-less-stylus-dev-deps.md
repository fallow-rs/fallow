### Fixed

- **`fallow dead-code` no longer reports `less` or `stylus` as unused when the
  project uses their stylesheets.** A bundler loads these packages for a `.less`,
  `.styl` or `.stylus` file, or for a `<style lang="less">` block, and no source
  file imports them. The credit needs a reachable stylesheet. Without one, the
  package is still reported.
  (Closes [#7379](https://github.com/fallow-rs/fallow/issues/7379))
