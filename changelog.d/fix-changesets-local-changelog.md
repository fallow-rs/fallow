### Fixed

- **Changesets: treat local `changelog` and `commit` modules in `.changeset/config.json` as entry points.**
  Relative paths resolve from the `.changeset` directory, for both strings and `[path, options]` tuples.
  Extensionless paths and `..` directory references resolve to matching source or index files.
  Package specifiers in those fields credit the named dependency instead of seeding entry points.
  (Fixes [#6632](https://github.com/fallow-rs/fallow/issues/6632))
