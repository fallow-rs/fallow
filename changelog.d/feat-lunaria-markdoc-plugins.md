### Added

- **Lunaria plugin.** A project with `@lunariajs/core` keeps `lunaria.config.*`
  and its default export used. Fallow also reads the files in
  `dashboard.customCss`, and the config that a
  `lunaria build --config <path>` script names.
  (Closes [#7223](https://github.com/fallow-rs/fallow/issues/7223))

### Fixed

- **Astro projects with Markdoc no longer report `markdoc.config.*`.** The new
  Markdoc plugin keeps the config used. It also credits the file, the export or
  the package that each `component(...)` call in the config names.
  (Closes [#7219](https://github.com/fallow-rs/fallow/issues/7219))
- **`fallow migrate` accepts the plugin keys `astro-markdoc` and `lunaria`.** It
  now says that Fallow detects the config of these tools. Before, it warned that
  Fallow has no plugin for them.
