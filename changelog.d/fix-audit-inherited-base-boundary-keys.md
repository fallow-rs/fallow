### Fixed

- **`fallow audit` keeps the boundary-edge and cycle keys of the whole base.** A base pass now reads these keys before it scopes the findings to the changed files. A boundary crossing or a cycle from an inherited base stays inherited when the change moves it to another file. Thanks [@brixtonpham](https://github.com/brixtonpham) for the patch in [#6112](https://github.com/fallow-rs/fallow/pull/6112). (Closes [#6105](https://github.com/fallow-rs/fallow/issues/6105))
