### Changed

- **Mutation plans and reports use ID epoch 2.** Operator mutant IDs survive
  whitespace changes, ordinary comments and narrower selections. Regenerate
  saved reports and review verdict keys before reusing them. A run ignores
  epoch 1 caches and refuses to resume an epoch 1 journal.
