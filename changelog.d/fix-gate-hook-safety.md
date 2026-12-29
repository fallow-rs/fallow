### Fixed

- **The commit gate no longer stalls on long commit messages with CRLF line endings on macOS.** Bash 3.2 runs `${var//$'\r'/}` in quadratic time on long strings. The gate now skips carriage-return stripping when a command is already too long for commit view classification, and strips carriage returns in chunks for shorter commands.

### Security

- **The commit gate disables `core.fsmonitor` on every `git` call.** Passing `-c core.fsmonitor=false` stops repository-configured fsmonitor programs from running during staged-content diff checks and other gate git commands.
