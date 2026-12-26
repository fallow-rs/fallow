### Added

- Add opt-in `unused-package-import` rule (`rules.unused-package-import`, default `off`) to report `#...` keys in `package.json#imports` that no file in the owning package imports. Production mode skips this rule.
- Add opt-in `missing-package-target` rule (`rules.missing-package-target`, default `off`) to report local target files referenced by `package.json#imports` or `package.json#exports` that do not exist on disk and map to no build-output source file or gitignored build output.
- Bump `CACHE_VERSION` (`4060` -> `4061`) and `DUPLICATION_CACHE_VERSION` (`4010` -> `4011`) because adding two entries to the `Rule` table shifts `cache_index()` for later rules and `Rule::COUNT` for group markers, and extraction now preserves `#...` dynamic import patterns.
