### Fixed

- **`fallow duplication --mode structural` now reports a renamed copy that
  imports a helper from the original file.** Before, structural mode split the
  clone when one file declared the helper and the other file imported it.
  Current `structural` groups stay unless a wider group covers them. Some
  groups can get a new handle when a wider group replaces them. A `threshold`
  gate can fail when the new lines pass the limit. The `exact` and `loose`
  modes do not change.
  (Closes [#8146](https://github.com/fallow-rs/fallow/issues/8146))
