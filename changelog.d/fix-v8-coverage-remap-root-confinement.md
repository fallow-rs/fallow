### Fixed

- **`fallow health --runtime-coverage` reads V8 positions from the executed script.** The line lengths in the source-map cache of the dump now come first. The file on disk is used only when the dump has no line lengths and the file has the length of the executed module. When no text agrees with the offsets, Fallow drops the script. So coverage from `tsx`, `ts-node`, the Node type transform and a stale bundle maps to the correct lines.
- **Runtime coverage block counts ignore scripts that have an unusable source map.** The offsets of such a script describe the executed text, so they no longer join with lines of the file on disk.
- **A single capture of a source-mapped script runs without a license.** Node internals, dependencies and the module function of the script made a second coverage file, and the coverage sidecar refused the run as a multi-capture run.
- **Runtime coverage keeps the block counts of a project below a `node_modules` folder.** Only a `node_modules` folder inside the project marks a dependency script.

### Security

- **A source map in a V8 dump cannot attribute runtime coverage to a file outside the project root.** Fallow drops coverage that maps through `..`, an absolute path, a `file://` URL or a symlinked folder to a location outside the root. The coverage sidecar does not get that script.
- **The base pass of `fallow audit --coverage` refuses the coverage links that the head pass refuses.** A dump link below the project root that leaves the root is not read, and the base cache key does not contain it.
