### Fixed

- **`fallow mutation` runs doubtful kills again with no parallel companion.**
  Parallel companions can share files or a database. One companion could then
  fail a test of another companion, and a mutant that no test detects became
  `killed`. The score was then too high. After the retries, one worker now runs
  each doubtful kill again while no other companion works. A kill is doubtful
  when an earlier run of the mutant passed, or when the killing test does not
  cover the mutant. It is also doubtful when the killing test failed without a
  mutant, or when a test of the same file gave a kill that did not repeat. A
  kill after a pass that does not repeat is `survived`, and each other one is
  `flaky`. The step never adds a kill. A score can thus go down, and a run with
  doubtful kills takes longer. When the time budget ends first, a doubtful kill
  with no earlier pass stays and has `unretried: true`. Some wrong kills of a
  covering test can also stay. When the tests share files and you need an exact
  score, use `--concurrency 1 --no-cache`.
  (Closes [#7464](https://github.com/fallow-rs/fallow/issues/7464))
