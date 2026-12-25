### Fixed

- **Fallow reads the schematics, migrations and builders of an Angular package.**
  The new `angular-collections` plugin reads the collection files that
  `package.json` names under `schematics`, `ng-update.migrations` and
  `builders`. Each `factory` or `implementation` module is an entry point, so
  these files and their helpers are no longer reported as `unused-file`. The
  helpers are now reachable, so Fallow can report an `unused-export` in them
  that the `unused-file` finding hid before.
  (Closes [#7377](https://github.com/fallow-rs/fallow/issues/7377))
