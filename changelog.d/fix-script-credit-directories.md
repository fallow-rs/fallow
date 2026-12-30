### Fixed

- **Fallow credits the config files that infrastructure commands name.**
  `RUN npx eslint --config tools/eslint-config.js .` in a `Dockerfile` keeps
  `tools/eslint-config.js`. The same applies to a `Procfile` and a `fly.toml`.
  (Closes [#8003](https://github.com/fallow-rs/fallow/issues/8003))
- **Fallow reads the `working_directory` of a CircleCI job.** Each step without
  its own `working_directory` uses the one of its job. The `path` of the
  `checkout` step sets the project root, so a job in `~/repo` still runs at the
  root. When the config does not show whether `~/project/app` is the root or a
  subdirectory, Fallow credits the scripts in both.
  (Closes [#8004](https://github.com/fallow-rs/fallow/issues/8004))
- **Fallow follows `cd ..` from the directory of a task or a hook.** This
  covers `dir` in a `Taskfile.yml`, `root` in Lefthook and the working directory
  of a `justfile` recipe. A `cd` out of the project credits no file.
  (Closes [#8005](https://github.com/fallow-rs/fallow/issues/8005))
