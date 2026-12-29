### Security

- **Engine Git subprocesses disable repository filters, config hooks, external diff drivers, pagers, and promisor lazy fetches.**
  - `git_command` sets `GIT_NO_LAZY_FETCH=1`, `GIT_ALLOW_PROTOCOL=none`, `--no-pager`, `log.showSignature=false`, and `diff.submodule=short`.
  - It clears `GIT_CONFIG` and `GIT_EXTERNAL_DIFF` while preserving caller-supplied `GIT_CONFIG_COUNT` and `GIT_CONFIG_PARAMETERS` (such as `safe.directory=*`).
  - It overrides configured `filter.*.{clean,process,smudge,required}` and `hook.*.command` keys (including empty driver names) through `GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_N` / `GIT_CONFIG_VALUE_N`, and fails closed when an adversarial config exceeds override caps.
  - Diff, log, show, and status callers also pass `--no-ext-diff`, `--no-textconv`, `--submodule=short`, and `--ignore-submodules=dirty` so submodule filters and diff drivers cannot run.
  - Partial-clone blob prefetch pins `GIT_ALLOW_PROTOCOL` to standard transports (`file:git:http:https:ssh`), passes `--no-auto-maintenance`, and enforces a strict allowlist on repository-local config keys so `core.sshCommand`, `remote.*.uploadpack`, `http.cookieFile`, `http.saveCookies`, `gc.*`, `maintenance.*`, `credential.*`, and unknown local keys refuse the fetch.
  - Known limit: in repositories with content-transforming clean filters such as Git LFS, stat-dirty files can appear changed until the Git index stat cache is refreshed.
