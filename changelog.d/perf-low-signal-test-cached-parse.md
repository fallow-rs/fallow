### Performance

- **The `low-signal-test` rule reads its facts from the parse cache.** The
  analyzer read and parsed each test file again on every run. The first parse
  now collects these facts, and a warm run reads them from the cache. With the
  rule on, `fallow audit` also no longer needs a base worktree for this rule.
  The findings do not change.

### Fixed

- **`fallow audit` marks `low-signal-test` findings correctly after a change to
  a `@ts-expect-error` comment.** The audit reused the head results for the
  base, so it reported new findings as inherited. The audit also uses the base
  worktree when the base text of a changed file is not valid UTF-8.
