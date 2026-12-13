### Fixed

- `dead-code` no longer reports a file or a package that an Eleventy template includes. The Eleventy plugin reads the static path of each `{% include "..." %}` tag in the Nunjucks and Liquid templates. A path into `node_modules` credits its package, and another path makes the included file an entry point. ([#6330](https://github.com/fallow-rs/fallow/issues/6330))
