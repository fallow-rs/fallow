### Fixed

- **A `fallow-ignore-next-line stale-suppression` comment now hides the stale suppression below it.** Each stale-suppression finding has a `suppress-line` action with this comment. Before, the comment had no effect, so the finding stayed. Now the comment hides the stale finding of the suppression on the next line, in `fallow dead-code` and for the stale `code-duplication` markers of `fallow dupes`. A `fallow-ignore-file stale-suppression` comment hides each stale suppression of its file. A `stale-suppression` comment is never stale itself, and a comment with no issue type does not hide a stale suppression. Thus a chain of comments cannot hide each other.
  (Closes [#5580](https://github.com/fallow-rs/fallow/issues/5580))
