### Fixed

- **`fallow migrate v4` now adds only the v3 test patterns that match at least one project file to `duplication.ignore`.** Before, the migration added all four globs (`**/*.test.*`, `**/*.spec.*`, `**/__tests__/**`, `**/__mocks__/**`) unconditionally, so the next run reported `duplication-ignore-unmatched` warnings for unused patterns, and a second migration demanded those globs again after removal. Projects upgraded on 4.0.x can remove the unmatched globs from `duplication.ignore`, and run `fallow migrate v4 --baseline <file> --write` if they keep a saved duplication baseline.
