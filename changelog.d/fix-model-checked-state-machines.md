### Fixed

- **`fallow audit` no longer compares against a wrong base commit when another audit holds the base snapshot.** The one-time snapshot of that case checked out the base ref again, not the SHA of the cache key. A fetch between the two steps gave a snapshot of another commit, and the cache then kept that result under the old SHA. The snapshot now checks out the SHA.
- **`fallow audit` no longer reuses a base snapshot that a cache removal left half deleted.** The removal now deletes the readiness mark of the snapshot first, so a removal that stops part way leaves an entry that the next audit builds again.
- **`fallow watch` runs again after the kernel drops file events.** An event queue overflow, for example during a large `git checkout` or `npm install`, gave one rescan event without paths, and the watch kept the old results. A rescan event now starts an analysis.
- **`fallow watch` runs again when a nested `.gitignore` or `.git/info/exclude` changes.** Discovery reads these files, but the watch reacted only to the root `.gitignore`.
- **The MCP server no longer leaves a CLI process running after the client disconnects.** The server now ends the process tree of each call that it drops before the call ends.
- **`fallow mutation --resume` no longer runs a mutant again that no target killed in the target-first mode.** The journal stores that result as final, and the resume now reads it.
- **A baseline save no longer leaves a cut file for a reader or after Ctrl-C.** Each `--save-baseline` write and the `regression.baseline` update of the config file now write a complete temp file and rename it into place. Before, a run that read the file during the save could stop with a parse error, and Ctrl-C could leave a cut baseline or a cut config file.
- **Ctrl-C during `fallow fix` no longer leaves temp files in the project.** The signal cleanup now deletes the staged temp files that the fix did not rename into place yet.
