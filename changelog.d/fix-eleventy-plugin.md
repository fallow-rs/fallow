### Fixed

- `dead-code` no longer reports the Eleventy config file and the modules that it imports as unused files. A new Eleventy plugin activates on `@11ty/eleventy`. It also keeps global data files, template data files, JavaScript templates and passthrough-copied scripts as entry points, and it reads the configured input and data directories. ([#6322](https://github.com/fallow-rs/fallow/issues/6322))
