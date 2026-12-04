### Added

- **`fallow schema` gives the long help of each flag.** A flag with a long help now has a `long_description` field next to `description`.
  (Refs [#4856](https://github.com/fallow-rs/fallow/issues/4856))

### Fixed

- **The flag tables of the fallow skill now match `fallow <command> --help`.** The skill reference kept its own flag descriptions. Many of them were older than the help, and some were wrong. The generator now writes each description from the long help of the flag, or else from the short help. Facts from the old descriptions that help to choose a flag are now in `--help`. Examples are the base check of `audit --gate new-only`, the fallback chain of `health --coverage`, and the hotspot penalty of `health --score`.
- **Four help texts are corrected.** `security --gate` now names the `newly-reachable` mode and says that this mode needs `--changed-since <ref>`. `audit --show-deprioritized` now says that it applies to the review brief, not to `--walkthrough`. `health --top` now says that it also limits file scores, hotspots and refactoring targets. `--group-by` now names all four modes, not only `owner` and `directory`.
  (Closes [#4856](https://github.com/fallow-rs/fallow/issues/4856))
