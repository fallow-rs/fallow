### Fixed

- **Protect user-edited managed hook scripts on install and uninstall.** `setup hooks` and `setup agent` compare gate scripts against the managed template instead of checking only the header marker. They exit with code 2 before changing hook settings or the script unless you pass `--force`.
- **Back up malformed hook settings under `--force`.** `setup hooks install` and `setup agent install --force` copy invalid `.claude/settings.json` or `.codex/hooks.json` files byte-for-byte to `<file>.fallow-bak` before replacement. They refuse symlinked backup paths that resolve outside the project root.
- **Report `user_edited: true` for modified managed hooks in status.** `setup hooks status --format json` compares Git and agent hook scripts against the managed templates so status agrees with uninstall.
