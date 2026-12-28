### Changed

- **The Claude Code gate also covers the `Monitor` tool.** The installed handler
  now has the matcher `Bash|Monitor`. Claude Code versions before 2.1.314 do not
  run a `Bash` hook for a `Monitor` command. Run
  `fallow setup hooks install --target agent` again to get the new matcher. Your
  own handlers keep their matcher, and a wider matcher on the fallow group stays.

### Fixed

- **The agent gate finds more git writes.** It now audits these commands:
  - a quoted command that git runs, for example
    `git submodule foreach 'git push'` or `git rebase --exec='git commit --amend'`;
  - a quoted here-document that a program of the same command runs, for example
    `python3 - <<'EOF' && echo done`, `ssh host <<'EOF'`, or a script that the
    command writes and then starts;
  - a write in a `case` pattern with parentheses, and the output of a group or a
    loop that a shell reads;
  - `git subtree push`.
- **The agent gate audits the tree that a quoted, wrapped or nested command
  names.** `git -C ../other -c user.name="A B" commit`,
  `env -C ../other git commit` and `bash -c 'git -C ../other commit'` now audit
  `../other` too.
- **The agent gate no longer audits a command because of a `[ ... ]` test.** A
  command such as `[ "$x" = 1 ] && echo "commit"` started an audit.
- **A file with the name of the gate script no longer changes the audit root.**
  The gate now accepts only a `fallow-gate.sh` with the marker line of a
  generated script.
- **`fallow setup hooks uninstall` no longer leaves a handler without its
  script.** It removes the fallow handler from each matcher group. When the
  settings file is not valid JSON and can hold the handler, the command stops
  and keeps the script.
- **Install and uninstall keep a handler that only names the gate script as an
  argument**, for example `/usr/bin/wc -l ./.claude/hooks/fallow-gate.sh`.

### Performance

- **The agent gate reads a long command faster in bash 3.2.** The scan time now
  grows with the length of the command, not with its square.
