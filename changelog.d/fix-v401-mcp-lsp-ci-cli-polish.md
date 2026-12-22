### Changed

- **The GitLab template rejects health and coverage inputs that the command does not use.** `FALLOW_SCORE`, `FALLOW_TREND` and `FALLOW_SAVE_SNAPSHOT` need `FALLOW_COMMAND=health`. `FALLOW_COVERAGE` and `FALLOW_COVERAGE_ROOT` need `health` or `audit`. The template ignored these inputs for an explicit command such as `dead-code`. The job now exits 2 before the analysis and names the correct command.

  The template prints `Scripts ready` for vendored scripts and for downloaded scripts. `README.md` and `Dockerfile` give a `docker run` command for Linux. The command uses the UID and GID of the checkout owner, and a writable `HOME`. (Closes [#7121](https://github.com/fallow-rs/fallow/issues/7121))
- **`fallow project info --affected-tests` reports the reason `test-alias` for a changed test alias file.** The reason was `setup-file`. Fallow still requires the full test run for this change. A file that is also a setup file keeps the reason `setup-file`. (Closes [#7122](https://github.com/fallow-rs/fallow/issues/7122))

### Fixed

- **`fallow-mcp` answers a stdio line that is not JSON with a JSON-RPC parse error.** The server skipped such a line, so the client got no answer. It now sends one error with code `-32700` for each such line. The session continues. `code_execute` also checks for an empty snippet before it starts QuickJS. (Closes [#7119](https://github.com/fallow-rs/fallow/issues/7119))
- **`fallow-lsp` sends VS Code commands only to a client that lists them.** Code lenses used `fallow.showReferences` and `fallow.noop` for each editor. Zed, Neovim and JetBrains IDEs do not have these commands. The VS Code extension now lists its commands when it connects. Other editors get the same lens text without a click action.

  The quick fix for an unused type now has the title `Remove unused type export`. The removal fixes link to the documentation of the rule. The VS Code and Neovim docs state that the editor `rules` setting only shows or hides findings. It does not turn on an opt-in rule. The Neovim example lists all supported file types and config file names. (Closes [#7120](https://github.com/fallow-rs/fallow/issues/7120))
- **The language server uses the new project boundary after a Git checkout appears.** The type-aware process kept the boundary that it got at its start. When you ran `git init` above an open project, type-aware analysis used the old boundary until you restarted the editor. Fallow now starts a new process when the boundary changes. (Closes [#6990](https://github.com/fallow-rs/fallow/issues/6990))
- **Security candidates and three CLI messages describe the situation correctly.** A `client-server-leak` candidate no longer calls an environment value a secret, because the rule knows only the name. The text asks you to confirm that the value is sensitive.

  The help of `--max-flag-age` names the necessary `--retirement` option. `fallow health --coverage` names the supported formats when it cannot read a file, for example an LCOV file. The mutation summary states that you can omit `--report` after a local run. (Closes [#7122](https://github.com/fallow-rs/fallow/issues/7122))
