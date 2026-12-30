### Fixed

- **Fallow credits the scripts and the packages that command files run.**
  `fallow dead-code` no longer reports `tools/gen.js` or `eslint` as unused
  when only one of these files runs `node tools/gen.js` or `npx eslint .`:
  - Git hooks now keep script files. This covers husky, Lefthook,
    simple-git-hooks and lint-staged.
  - `Dockerfile`, `Procfile` and `fly.toml` now keep packages.
  - The root `Makefile`, `justfile` and `Taskfile.yml` now keep both.
  - CircleCI, Bitbucket Pipelines, Azure Pipelines, Buildkite, Drone,
    Travis CI and Woodpecker files now keep both.
