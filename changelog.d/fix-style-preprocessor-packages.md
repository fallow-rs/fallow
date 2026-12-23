### Fixed

- **`less`, `stylus` and `sugarss` are no longer unused when a stylesheet needs them.** Vite, webpack and the Angular CLI load these packages for a stylesheet in that language, and no source file imports them. Fallow reported them as unused, and `fallow fix` could remove them. Fallow now credits the package when a reachable module is or imports such a stylesheet, or has a block such as `<style lang="less">`. A project without such a stylesheet still gets the finding. (Closes [#7379](https://github.com/fallow-rs/fallow/issues/7379))
