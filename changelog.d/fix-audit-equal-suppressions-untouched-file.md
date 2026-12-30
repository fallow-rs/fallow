### Fixed

- **`fallow audit` keeps base line identity for equal suppressions in untouched files.**
  When an untouched file has two equal suppression comments, `fallow audit` now
  compares their lines against the base snapshot. The existing finding stays
  inherited, and `fallow audit` reports the newly stale suppression at its true
  line. (Closes [#7979](https://github.com/fallow-rs/fallow/issues/7979))
