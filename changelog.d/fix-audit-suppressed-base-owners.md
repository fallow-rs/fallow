### Fixed

- **`fallow audit` keeps old findings behind an inline suppression inherited after a config change.**
  A `fallow-ignore` comment or an `@expected-unused` tag can hide an unused
  file or an unused export on the base. When a config change makes that code
  reachable, `fallow audit` no longer reports its old unused exports, types and
  members in unchanged files as introduced. It still reports a suppression that
  the change makes stale.
  (Closes [#7980](https://github.com/fallow-rs/fallow/issues/7980))
