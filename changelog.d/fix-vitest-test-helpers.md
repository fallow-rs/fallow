### Fixed

- **`fallow dead-code` reports the unused exports of a helper below `__tests__/` when Vitest defines inline projects.** A config with only inline `test.projects` kept the static `**/__tests__/**` entry pattern, so each helper module there was an entry point and no export of it was reported. Such a config now replaces the static patterns, as a root `test.include` does. A config keeps the static patterns when its `test.projects` has a string entry, a spread or a call, or when fallow cannot read the include values of a project in full.
  Thanks [@neumaennl](https://github.com/neumaennl) for the report. (Closes [#5554](https://github.com/fallow-rs/fallow/issues/5554))
