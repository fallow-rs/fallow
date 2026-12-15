### Added

- **Rule codes work as config keys.** Each report code, for example `unused-export`, now sets the severity of its rule in `rules` and `overrides[].rules`. This includes `missing-suppression-reason`, `weakened-test`, `boundary-coverage` and `boundary-call-violation`. The older keys keep working. A config can use a code in one file and the older key in an `extends` base. One file that gives one rule two different severities stops with exit code 2. In this version, the three boundary rules share one severity, so a boundary code needs all three boundary keys with the same value.
- **Rule codes work in suppression comments.** `fallow-ignore-next-line` and `fallow-ignore-file` now accept `coverage-gap`, `weakened-test` and `boundary-coverage` next to the older tokens.
- **`fallow migrate v4` rewrites suppression comments.** This covers the comments in each analyzed source file and the `#` comments in `pnpm-workspace.yaml`. The preview shows each file that changes, and `--write` applies the change. Only the tokens change, so the comment style and the reason stay. Text that only looks like a comment, for example in a string, in JSX text or in a template attribute, does not change.
  - v3 applies a boundary token to all three boundary rules, and v4 applies each code to its own rule. The rewrite therefore adds each boundary code that the comment suppressed in v3. v4 reports a code that a comment does not need as a stale suppression.
  - The preview lists each comment that needs a manual check with its file and line: an unknown token, with the closest code, and a marker that is not in a confirmed comment.

### Changed

- The extraction cache version changes, because more suppression tokens now parse. The first run after the upgrade parses each file again.
