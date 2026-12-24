### Fixed

- **`fallow setup agent install` replaces an unedited gate script of each earlier release.** The command refused a gate script from 3.53.0 or older as "modified after fallow generated it" and wrote no file. `fallow setup hooks install --target agent` and `fallow setup agent uninstall` refused it too. Fallow now recognizes the unedited script of each release since 2.46.0. (Closes [#7507](https://github.com/fallow-rs/fallow/issues/7507))
- **The summary of `fallow setup agent install` no longer says that other steps ran when a refused gate script stopped the run.** It now says that no other step ran.
