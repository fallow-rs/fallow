### Fixed

- **The extraction cache version is now 516.**
  Two changes set the version to 515 with different cache data: the
  template stylesheet links
  ([#5713](https://github.com/fallow-rs/fallow/pull/5713)) and the heritage
  clauses of unexported base classes
  ([#5712](https://github.com/fallow-rs/fallow/pull/5712)). A cache that a
  build with only one of the two changes wrote could then load in a build
  with both. The new version makes fallow parse each file again.
