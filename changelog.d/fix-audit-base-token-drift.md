### Fixed

- **`fallow audit --base` keeps an old Tailwind arbitrary value inherited when another file also uses it.** A `css-token-drift` finding for an arbitrary value names one use of the value. The head run names a use in a changed file, but the base run named the first use in any file. When an unchanged file sorted first, the keys did not match, and the finding on an unchanged line was marked introduced. The base now holds a key for each file that uses the value, so the finding is introduced only when the changed file did not use the value at the base. The audit base snapshot cache is rebuilt once.
  (Closes [#5537](https://github.com/fallow-rs/fallow/issues/5537))
  Thanks [@aloneangel45](https://github.com/aloneangel45) for the first fix in [#5546](https://github.com/fallow-rs/fallow/pull/5546), and [@kanpai-coder](https://github.com/kanpai-coder) for the report.
