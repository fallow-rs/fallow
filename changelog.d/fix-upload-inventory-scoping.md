### Added

- **`fallow coverage upload-inventory --include-paths <glob>` limits the upload to matching files.** The flag is repeatable. It applies to the functions, the caller edges and the entry routes. A file that matches `--exclude-paths` stays out, also when it matches an include. A monorepo can now upload one service with one include glob instead of an exclude glob for each other folder.

### Fixed

- **`fallow coverage upload-inventory --with-callers` now applies `--exclude-paths` to caller edges and routes.** Before, an excluded file could still appear as an importer in `callerEdges`, as a route in `routes`, and as a route id in `routeIds` of a function in scope. Now the upload names only files in scope. The route walk still passes through excluded files, so a route in scope keeps its reach.
- **`fallow coverage upload-inventory` now reads the global `--production` and `--no-production` flags.** Before, the command ignored them and read production mode from the config file only. With `--production`, test files are no longer in the inventory, the caller edges or the routes.
