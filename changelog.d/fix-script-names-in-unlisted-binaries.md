### Fixed

- **`unlisted-binary` no longer reports a script name or a port of `start-server-and-test`.** In
  `start-server-and-test dev http://localhost:3000 test:e2e`, the names `dev` and `test:e2e` are
  scripts of the same `package.json`. An argument that is no script of that package still counts as a
  command.
  After a `cd` or a package selection such as `pnpm --filter web exec`, the scripts of each workspace
  package count.
