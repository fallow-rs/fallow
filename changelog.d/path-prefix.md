### Performance

- **Fallow compares path prefixes faster.** It compares eight bytes at a time,
  not one path component at a time. A warm `fallow dead-code` run used 3% to
  13% fewer instructions on six public projects.
  (Refs [#7066](https://github.com/fallow-rs/fallow/issues/7066))
