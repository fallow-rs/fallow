### Fixed

- **Static `child_process`, `execa`, `zx`, and `Bun` process calls now credit declared dependencies and script files through the module graph.**
  Static program arguments (such as `spawn("node", ["scripts/build.js"])`, `execFile("tsx", ["scripts/gen.ts"])`, and `Bun.spawn(["node", "scripts/task.ts"])`) and shell commands (`exec`, `execSync`, `execaCommand`, `$` templates) now create side-effect graph edges to discovered script files and credit declared packages from reachable modules.
  Unreachable modules do not keep spawned scripts or dependencies alive.
  Bumped extraction `CACHE_VERSION` to `561` (new `CommandInvocation.args` field) and `GRAPH_CACHE_VERSION` to `167` (persisted graph includes process-command script edges).
  (Closes [#6770](https://github.com/fallow-rs/fallow/issues/6770))
