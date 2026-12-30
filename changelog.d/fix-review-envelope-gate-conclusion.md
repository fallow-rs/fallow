### Fixed

- **Review envelopes report `failure` when an enforced gate fails.**
  `meta.check_conclusion` of `--format review-github` was `success` or
  `neutral` when a gate without a finding failed the run, for example
  `--fail-on-parse-error`, `--fail-on-stale-baseline` or
  `--fail-on-regression`. It is now `failure` on a live run and on
  `fallow report --from`. A saved `audit --brief` report does not record its
  gates, so its envelope keeps the conclusion of the audit verdict.
  The `exit_code` in the `review-github` and `review-gitlab` envelopes of
  `fallow audit --brief` is now the advisory exit code of the brief. A saved brief of an incomplete run no longer shows a
  failed `type-aware-require` gate.
  (Closes [#7886](https://github.com/fallow-rs/fallow/issues/7886))
