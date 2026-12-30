### Fixed

- **Review envelopes report `failure` when an enforced gate fails.**
  `meta.check_conclusion` of `--format review-github` was `success` or
  `neutral` when a gate without a finding failed the run, for example
  `--fail-on-parse-error`, `--fail-on-stale-baseline` or
  `--fail-on-regression`. It is now `failure` on a live run and on
  `fallow report --from`. The `exit_code` in the `review-github` and
  `review-gitlab` envelopes of `fallow audit --brief` is now the advisory exit
  code of the brief.
  (Closes [#7886](https://github.com/fallow-rs/fallow/issues/7886))
