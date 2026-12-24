### Fixed

- **VS Code shows the correct complexity numbers.** The text at the end of a
  line added the same numbers one time for each limit that the function exceeds,
  so `+6` became `+18`. The editor also showed the same code lens, hover entry
  and Health view row two or three times.
  (Closes [#7547](https://github.com/fallow-rs/fallow/issues/7547))
