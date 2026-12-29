### Fixed

- **`fallow security` now checks environment names before it reports a client leak.** The default report keeps a trace with a name such as `DATABASE_URL` or `API_TOKEN`. Fallow counts a trace with only `PORT` and `HOST` as one omitted match. Use `--candidates` or `--only-rules client-server-leak` to include it.
