### Fixed

- **The type-aware sidecar no longer writes "context canceled" to stderr at exit.**
  The sidecar ended the TypeScript backend with SIGTERM after it closed the
  input of the backend. When the signal arrived first, the backend wrote
  "context canceled" to the stderr that it shares with the sidecar. The
  sidecar now ends the backend through the end of its input only. A backend
  that is still alive after 5 seconds gets SIGKILL. Windows keeps its own
  process kill, which writes no text.
  (Closes [#4325](https://github.com/fallow-rs/fallow/issues/4325))
