### Fixed

- **fallow stops faster and more reliably after Ctrl+C.** fallow no longer starts a
  `kill` program from `PATH` to end its child processes on macOS and Linux. On
  macOS, fallow no longer waits half a second for child processes that already
  ended. On Windows, `fallow mutation` no longer waits for almost half a second
  for each temporary lock file.
- **A background process no longer blocks a nested fallow run.** When fallow runs
  a command inside another fallow process, a process that the command left in the
  background could hold the output open and stop the run forever. fallow now keeps
  the first 16 MiB of each output stream of such a command.
- **fallow starts child processes on Windows when security software adds a thread
  to them.** The start failed when that thread came before the main thread.
