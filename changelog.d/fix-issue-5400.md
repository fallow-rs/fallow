### Fixed

- **`fallow security` no longer reports `secret-pii-log` for a log of record identifiers only.**
  Before, a log call such as `logger.info({ input: { id } })` was a candidate when `id` came from request input.
  Now the row skips a log argument when each value that the argument reads is an identifier field.
  An identifier field is `id`, `_id`, `uuid`, a camel-case `Id` or `Uuid` suffix (`userId`, `templateIds`), or a snake-case `_id` or `_uuid` suffix (`user_id`).
  A path that names a credential or personal data is not an identifier field, so `req.session.id` and `input.nationalId` are still reported.
  These name parts mark such a path: `session`, `token`, `secret`, `password`, `key`, `cookie`, `ssn`, `passport`, `national`, `tax`, `birth` and `phone`.
  A log of any other value is still reported, for example `email`, the whole input object, a call result, a spread or an optional chain.
  The check reads names, not where a value comes from: `const { email: id } = input` followed by a log of `id` is not reported.
  (Closes [#5400](https://github.com/fallow-rs/fallow/issues/5400))
