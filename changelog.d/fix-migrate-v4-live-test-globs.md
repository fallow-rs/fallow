### Fixed

- `fallow migrate v4` and `fallow migrate --from` now add or suggest only the v3 test patterns that match at least one project file. Projects upgraded on 4.0.x can remove unmatched globs from `duplication.ignore`, then run `fallow migrate v4 --baseline <file> --write` if they keep a saved duplication baseline. If a project adds files matching a dropped pattern later, v4 analyzes those files unless you add the pattern to `duplication.ignore`.
