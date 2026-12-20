### Fixed

- **`fallow migrate v4` preserves the v3 duplication test-file set when a gate or config depends on it.** Version 3 skipped only `**/*.test.*`, `**/*.spec.*`, `**/__tests__/**` and `**/__mocks__/**`. Version 4 excludes all detected test files by default via `duplication.tests.ignore` (including `**/test/**` and `**/tests/**`), even when `ignoreDefaults` is `false`.
- For configs with a `threshold`, a duplication baseline, `ignoredClones`, or `--preserve-v3-defaults`, `migrate v4` sets `duplication.tests.ignore` to `false` and adds the four v3 patterns to `duplication.ignore`.
- For configs with `ignoreDefaults: false` or `tests.minTokens`/`tests.minLines` and no `tests.ignore`, `migrate v4` sets `duplication.tests.ignore` to `false` without adding the four patterns. Other ungated configs inherit `duplication.tests.ignore: true`.
- For a threshold in a script or a CI file, `migrate v4` prints only the missing settings as a manual step with the file and line. It also flags `--threshold 0` and `--dupes-threshold`.
