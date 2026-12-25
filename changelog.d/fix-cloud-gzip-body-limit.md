### Fixed

- **A gzip cloud response over 256 MiB now fails with a clear size error.** Before, Fallow cut the response at the limit and then reported a misleading decode or parse error.
