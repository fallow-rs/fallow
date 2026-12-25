### Fixed

- **Fallow reads the commands of a nodemon config and of a PM2 ecosystem file.** It reported a server as an unused file when only `exec` in `nodemon.json` or an app in `ecosystem.config.js` started it. It also reported the runner, for example `ts-node`, as an unused dependency. `ecosystem.config.mjs` is now a config file of PM2.
- **Fallow reads the hooks, the watch commands and the file tasks of mise.** It reported a script as an unused file when only `[hooks]`, `[[watch_files]]` or the `file` of a task named it, or when it was in a task directory such as `mise-tasks/`.
