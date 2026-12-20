### Breaking

- **Select unused and misplaced dependencies separately.** Use `--unused-deps`
  for unused packages and `--misplaced-deps` for packages in the wrong section.
  Use `--unused-deps --misplaced-deps` to keep the v3 selection. With only
  `--unused-deps`, JSON gives the count in `misplaced_dependencies_hidden`.
  If a regression baseline includes misplaced packages, use both flags or
  save a new baseline for unused packages alone.
  ([#4114](https://github.com/fallow-rs/fallow/issues/4114))
