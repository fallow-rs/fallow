### Performance

- **Fallow sorts its findings faster.** Each sort by path compares eight bytes
  at a time. A warm `fallow dead-code` run used about 1% to 2% fewer instructions on
  six public projects.
  (Refs [#7066](https://github.com/fallow-rs/fallow/issues/7066))
