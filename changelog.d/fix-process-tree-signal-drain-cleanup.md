### Fixed

- **Ctrl+C ends child processes without a `kill` program.** On macOS and Linux,
  fallow started `kill` from `PATH` to end some child processes. It failed when
  `PATH` had no such program. fallow now asks the system directly. On macOS, it
  also no longer waits for a child process that already ended.
- **Ctrl+C no longer waits for deleted lock files on Windows.** `fallow mutation`
  could wait for almost half a second for each temporary lock file.
- **A background process no longer blocks a nested fallow run.** When fallow runs
  a command inside another fallow process, a process that the command left in the
  background could hold the output open and stop the run forever. fallow now keeps
  the first 16 MiB of each output stream of such a command.
- **fallow starts child processes on Windows when security software adds a thread
  to them.** The start failed when that thread came before the main thread.
