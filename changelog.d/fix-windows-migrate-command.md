### Fixed

- **On Windows, the `fallow migrate v4` command in an error message works in `cmd`, PowerShell and Git Bash.** An error for a v3 config or a v3 baseline names the command that converts the file. Fallow put a path of that command in single quotes, which `cmd` reads as a part of the path. Fallow now writes the path with forward slashes, and puts a path with a space in double quotes. For a path with a character such as `$` or `%`, which the shells read in different ways, the message shows no complete command.
