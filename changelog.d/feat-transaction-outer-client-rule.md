### Added

- **The rule `write-outside-transaction` finds database writes that a rollback
  does not undo.** The rule reports a Prisma or Drizzle write in a transaction
  callback that uses the client which opened the transaction, for example
  `prisma.payment.create(...)` in `prisma.$transaction(async (tx) => { ... })`.
  The finding names the call to use instead. The rule is `warn` by default, so
  `--ci` and `--fail-on-findings` can fail on new findings after an upgrade.
  Set `"write-outside-transaction": "off"` when the project carries the
  transaction through `AsyncLocalStorage`. The extraction cache has a new
  version, so the first run after the upgrade parses each file again. (Closes
  [#7816](https://github.com/fallow-rs/fallow/issues/7816))

### Fixed

- **`fallow dead-code --explain` describes every section.** The flag printed no
  description for 19 rules, for example `unused-component-prop` and
  `low-signal-test`.
