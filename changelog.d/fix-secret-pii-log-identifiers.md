### Fixed

- **`fallow security` no longer reports `secret-pii-log` for a log of identifiers and metadata fields.**
  Before, a log call such as `logger.info({ input: { teamId, range, from, to } })` was a candidate, because `range`, `from` and `to` are not identifier fields.
  Now the row also accepts these metadata fields next to identifier fields:
  - an enum, version or count noun: `type`, `kind`, `mode`, `status`, `role`, `version`, `count` and `counter`, also as a suffix (`envelopeType`, `document_status`) and in the plural (`roles`, `statuses`);
  - a date range or page window name: `range`, `from`, `to`, `period`, `limit`, `offset`, `page` and `perPage`;
  - a boolean flag with an `is`, `has`, `send` or `notify` prefix, such as `isPublic` or `sendEmail`.
  A flag name with an address word, such as `sendTo`, `sendToEmail` or `notifyBcc`, is still reported.
  `event` is still reported, because a serverless handler and a chat webhook use `event` for the whole request or message.
  A path with a credential or personal-data part, such as `input.session.status`, is still reported.
  The row now also counts these parts as personal data: a request header (`req.headers.from`), and a health or personal-category name such as `bloodType`, `hivStatus` or `maritalStatus`.
  The check reads names, not values: a local `to` that holds an e-mail address is not reported.
  The extraction cache version changes, so the first run after the upgrade parses each file again.
  (Closes [#6310](https://github.com/fallow-rs/fallow/issues/6310))
