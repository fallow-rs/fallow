### Fixed

- `fallow migrate v4` lists the rules that no longer fail gates by default,
  even if the project has no config file. To keep these gates, set the
  severity to `error` or use `--preserve-v3-defaults`.
