### Fixed

- **`fallow migrate v4` keeps the duplication settings of an extended config.** A config that extends another config kept neither the inherited `mode` nor the inherited `ignoreSymlinks`. A duplication baseline in the extended config stopped the next run with exit code 2.
