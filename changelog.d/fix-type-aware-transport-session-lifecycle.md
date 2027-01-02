### Fixed

- **Type-aware warnings no longer end a long editor or MCP session.** Before, a persistent session stopped its companion after 16 KB of `stderr` output in total. Fallow now drains `stderr` and saves the last part for error messages.
- **The type-aware timeout now includes the time to send the request.** Before, a companion that did not read `stdin` could block an editor or MCP session without a limit. Fallow also skips retries after a timeout, an oversized response, or an oversized request payload.
- **Leftover background processes no longer stall a finished type-aware run until the timeout.** When a companion exits while a child leaves `stdout` or `stderr` open, Fallow ends the leftover tree after a short grace period.
- **Fallow stops sending signals to a type-aware companion after that process exits.** The operating system can assign the old process ID to another program once the companion ends.
- **The type-aware companion excludes workspace-root directories from its `PATH`.** A `node` binary in `node_modules/.bin` at the workspace root, or under a symbolic link such as `/tmp` on macOS, no longer runs.
- **On Windows, Fallow uses `FALLOW_TYPE_AWARE_SCRIPT` only when you set `FALLOW_TYPE_AWARE_BIN`.**
