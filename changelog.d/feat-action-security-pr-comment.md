### Added

- **The GitHub Action supports sticky PR comments for `command: security`.**
  Set `comment: true` on a pull request step that runs `command: security` to
  post the sanitized security report as a sticky PR comment. The comment shows
  the candidate count, location, kind, severity, sink, gate result, and
  verification warning without source snippets or secret values. It defaults
  to the `fallow-security` marker id so it does not overwrite an `audit` or
  `dead-code` comment on the same pull request, honors `comment-id`, updates
  an existing comment when candidates clear, and skips creating a new comment
  on a clean run. Workflows that already set both `command: security` and
  `comment: true` now post this sticky comment instead of skipping it.
