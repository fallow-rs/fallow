### Fixed

- **Protect user-edited managed gate scripts on install and uninstall.** `setup hooks` and `setup agent` verify gate script bytes and `GATE_SCOPE` against the current and known historical managed templates before changing settings or any selected harness. They exit with code 2 unless you pass `--force`.
- **Back up malformed hook settings under `--force`.** `setup hooks install --force` and `setup agent install --force` write invalid `.claude/settings.json`, `.codex/hooks.json`, and `.cursor/hooks.json` files byte-for-byte to `<file>.fallow-bak` with `create_new` and `O_NOFOLLOW`, preserving original file permissions. They refuse unreadable settings, existing backups, and symlinked backup paths that leave the project root.
- **Report `user_edited` accurately in hook and agent status.** `setup hooks status` and `setup agent status` compare project and user-scope Git and agent hooks against the current and `v3.59.1` managed templates so status agrees with uninstall.
