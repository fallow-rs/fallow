### Fixed

- **Engine Git error classification now works under non-English system locales.** Rust engine Git subprocesses started through `fallow_engine::git_env` inherited the host `LANG` and `LC_ALL` settings, so localized stderr such as `不是一個 git 版本庫` missed the `"not a git repository"` check and revision-error shallow-clone hints, misreporting `request_outcomes["changed-since"].reason` as `git-failed` instead of `not-a-repository`. `git_command_with_repository_hooks` now sets `LC_ALL=C` so engine Git subprocesses emit untranslated English diagnostics.
