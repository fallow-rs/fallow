### Fixed

- **`fallow dead-code` finds knex migrations and seeds below a directory constant made from `import.meta.url`.** A knexfile can declare `const dirname = path.dirname(fileURLToPath(import.meta.url))` and join `migrations.directory` or `seeds.directory` to it, as in `path.join(dirname, "db/migrations")`. Fallow now reads that path as relative to the config file and no longer reports those files as unused. This applies to one directory and to a list of directories.

  Other config readers accept the same constant in lists of paths and in aliases. Other options that hold one path do not follow it yet. The constant must be the only binding of its name, at the top level, with no write to it. `dirname` and `fileURLToPath` must be imports from the Node `path` and `url` modules, and the config must not replace them. (Closes [#6962](https://github.com/fallow-rs/fallow/issues/6962))
