### Fixed

- **`fallow security` now checks environment names before it reports a client leak.** The default report selects the shortest trace with a sensitive name such as `DATABASE_URL` or `API_TOKEN` per client root. Fallow counts a trace with only `PORT` and `HOST` as one omitted match. Use `--candidates` or `--only-rules client-server-leak` to include it. If the filter would hide every failure, `--gate new` exits with code 2.
