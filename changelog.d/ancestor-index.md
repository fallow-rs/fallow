### Performance

- **Fallow finds the package of a file faster in a monorepo.** It examines only
  the parent folders that can be a package root. A warm `fallow dead-code` run
  used 2% to 10% fewer instructions on six public projects.
  (Refs [#7066](https://github.com/fallow-rs/fallow/issues/7066))
