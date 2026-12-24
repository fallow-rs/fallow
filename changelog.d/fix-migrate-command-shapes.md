### Fixed

- **`fallow migrate v4` finds commands in a subshell and in more YAML forms.** The migration did not see a command in `(cd app && fallow check)`, in a YAML list such as `script: ["npx fallow dupes"]` or in `{ run: npx fallow dupes }`. It now changes the command or names it. For a command on several lines without a block scalar, the migration changed only the first line. It now leaves the command unchanged and names it. (Closes [#7502](https://github.com/fallow-rs/fallow/issues/7502))
