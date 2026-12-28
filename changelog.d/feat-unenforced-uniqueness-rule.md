### Added

- **Fallow reports a uniqueness check that the database does not enforce.** The
  new rule `missing-unique-constraint` reports a Prisma or Drizzle create that
  runs only when a read finds no row, while no unique constraint covers the
  checked fields. Two requests at the same time can both find no row and both
  create it. The finding names the model, the fields and the constraint to add.
  The rule defaults to `warn`, so a run with `--ci` or `--fail-on-findings`
  can now fail on such a finding. Set `rules.missing-unique-constraint` to
  `off`, or suppress one line with
  `// fallow-ignore-next-line missing-unique-constraint`.
  Projects without such a create do no schema work.
  The extraction and duplication caches have a new version. The first run after
  the upgrade parses each file again.
- **`fallow audit --fail-on-weakening` detects a removed unique constraint.** The
  new kind `unique-constraint-removed` reports a Prisma or Drizzle model that
  loses a unique constraint while the model still has its fields. It also
  reports a unique index that a new SQL migration drops. The review brief shows
  the same signal, and its `schema_version` is now 2.
  `audit.failOnWeakening: true` and a bare `--fail-on-weakening` now also arm
  this kind. To leave it out, list the other kinds.
