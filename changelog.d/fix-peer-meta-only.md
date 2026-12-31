### Fixed

- **`fallow dead-code` no longer reports a database driver that Knex or Sequelize lists as an optional peer.** `fallow fix` removed the driver, and the application then failed when it created the Knex or Sequelize instance. Fallow already keeps an optional peer of a used package, but it took the names from `peerDependencies` only. Knex and Sequelize name drivers such as `pg`, `mysql2` and `sqlite3` only in `peerDependenciesMeta`. Fallow now reads such an entry with `optional: true` as an optional peer, for every installed package and for the peers of the project itself.
