### Fixed

- **`fallow migrate v4` prints a note for each CI input that the command does not use.** The v4 GitHub Action and GitLab template exit 2 for such an input, for example `gate` with `command: health`. The migration did not mention it, so the upgraded job failed. The note gives the line, the command, and the commands that use the input. For GitLab, the migration reads the command and the variables through parent jobs, local includes, rules and matrix entries. It does not remove an input. (Closes [#7311](https://github.com/fallow-rs/fallow/issues/7311))
