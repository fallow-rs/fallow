### Fixed

- **A class member stays used when a helper passes the instance on.** A helper
  can get an instance from an imported factory (`const store = await
  createStore()`) and give it to its users as `store`. Fallow reported the
  members that only those users read as `unused-class-member`. These reads now
  count, also through a callback parameter, `.then()`, a nested
  helper or a helper with more than one `return`.
  (Closes [#7289](https://github.com/fallow-rs/fallow/issues/7289))
