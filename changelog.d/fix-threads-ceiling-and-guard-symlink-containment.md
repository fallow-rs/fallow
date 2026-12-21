### Fixed

- **Enforce a 256-thread ceiling and handle thread pool startup errors cleanly.** `--threads` rejects values above 256 with exit code 2 before pool allocation. Automatic thread sizing (`0`) resolves to a bounded count, and worker pool startup failures return exit code 2 instead of aborting.
- **Resolve symlinked project root aliases and reject outward symlinks in `fallow guard`.** Absolute targets under symlinked roots such as `/tmp` now resolve to project-relative paths, including non-existent future paths. Fallow rejects outward and dangling symlinks inside the project with exit code 2.
