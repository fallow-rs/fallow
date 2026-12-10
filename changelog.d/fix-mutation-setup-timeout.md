### Added

- **Add `mutation.setupTimeout` config key and per-file dry-run stall resets for `fallow mutation`.**
  The mutation companion now emits a `dry_run_progress` notification after each completed test file across Vitest, `node:test`, and `bun test`.
  Each valid notification resets the dry-run stall timer, so multi-file batches whose files finish below `--setup-timeout` no longer time out when their combined duration exceeds it.
  A single hung test file still fails at the timeout, and out-of-order or unexpected progress lines fail closed as a protocol fault.
  Projects can now persist the limit with `mutation.setupTimeout` (for example `"5m"`), with `--setup-timeout` taking precedence.
  (Closes [#6129](https://github.com/fallow-rs/fallow/issues/6129))
