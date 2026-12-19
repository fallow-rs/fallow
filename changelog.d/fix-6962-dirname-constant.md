### Fixed

- **Config readers follow a directory constant made from `import.meta.url`.** A config that declares `const dirname = path.dirname(fileURLToPath(import.meta.url))` and joins a path to it, as in `path.join(dirname, "db/migrations")`, now gives that path as relative to the config file. The constant must be the only binding of its name at the top level, with no write to it. The knex plugin uses this for `migrations.directory` and `seeds.directory`, so `fallow dead-code` no longer reports those files as unused. (Closes [#6962](https://github.com/fallow-rs/fallow/issues/6962))
