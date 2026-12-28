### Added

- **`fallow audit` reports a migration that drops a column which the running
  version still selects.** The new rule `dropped-mapped-column` compares each
  SQL migration that the change adds with the Prisma or Drizzle schema at the
  merge base. It reports a dropped or renamed column or table that the base
  schema still maps. Prisma and Drizzle select every mapped column by default,
  so the previous version fails during a rolling deploy or after a rollback.
  The rule defaults to `warn`. Set `rules.dropped-mapped-column` to `off` when
  the project stops the app before it migrates. In a `.sql` file, use
  `-- fallow-ignore-next-line dropped-mapped-column` for one finding.
  Changes without a new migration file do no extra work.
  The extraction and duplication caches have a new version, because the rule
  table has a new entry. The first run after the upgrade parses each file again.
