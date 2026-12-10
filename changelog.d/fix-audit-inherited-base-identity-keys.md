### Fixed

- **`fallow audit` keeps unscoped base identity keys and inherited rename paths before focus filtering.** Base passes now capture the identity keys of unlisted dependencies, unlisted binaries, package cycles, and prop-drilling chains before scoping findings to the focus set, and each inherited base pass adds its own pre-rename paths to its focus set so findings on renamed inherited files remap onto head paths instead of reading as introduced. (Closes [#6113](https://github.com/fallow-rs/fallow/issues/6113))
