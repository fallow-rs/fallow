### Fixed

- **JSDoc `typeof import("./a.js")` now credits the exports of the module.** Before, Fallow reported each export of the module as `unused-export`, and `fallow fix` offered to remove them. Literal bracket keys (`(typeof import("./a.js"))["name"]`) credit only those exports, and unqualified `typeof import("./a.js")` credits every export of the module. Both cache versions change, so the first run after the upgrade rebuilds the caches. (Closes [#7664](https://github.com/fallow-rs/fallow/issues/7664))
