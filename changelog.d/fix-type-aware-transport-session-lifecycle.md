### Fixed

- **Warnings from the type-aware companion no longer end a long editor or MCP session.** Before, a session stopped its companion after 16 KB of warnings in total. Fallow now reads all warnings and keeps the last part for error messages.
- **The type-aware time limit now includes the time to send the request.** Before, a companion that did not read its input could block an editor or MCP session without a limit. Fallow also no longer repeats a request that timed out or that is too large.
- **A type-aware run no longer waits for the full time limit when a leftover background process keeps the companion output open.**
- **Fallow no longer sends a stop signal to the process ID of a companion that already ended.** The system can give that ID to another program.
- **The type-aware companion ignores `node` in the `node_modules/.bin` directory of the workspace root.** It also ignores that directory when the project path contains a symbolic link, such as `/tmp` on macOS.
- **On Windows, Fallow uses `FALLOW_TYPE_AWARE_SCRIPT` only together with `FALLOW_TYPE_AWARE_BIN`.**
