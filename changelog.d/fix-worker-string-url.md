### Fixed

- **A worker that `new Worker("worker.js")` loads is no longer an unused file.** A browser resolves the string URL of a `Worker` or `SharedWorker` against the URL of the page. Fallow now resolves the URL from each HTML page that runs the script: through a `<script src>`, an inline script, or a chain of static imports from a page script. When no known page runs the script, Fallow adds no edge. A URL that names no project file is not an `unresolved-import`. ([#6321](https://github.com/fallow-rs/fallow/issues/6321))
