### Performance

- **`fallow dead-code` does less repeated file work on monorepos with many packages.** Plugin detection, script analysis, the hook scan and entry point discovery run one time for each workspace package. A guarded read no longer takes a global lock and a `realpath` call, one directory listing answers the probes of config names that do not exist, and a config without the needed key is not parsed. The findings and the JSON output do not change. (Refs [#5770](https://github.com/fallow-rs/fallow/issues/5770))
