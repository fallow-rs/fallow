### Fixed

- **Agent commit gate now follows Windows drive-letter paths.** On Windows (Git Bash, MSYS2, and Cygwin), the agent gate now treats drive-letter paths such as `C:/repo` and `C:\repo` as absolute in `cd`, `git -C`, chained commands, and `--git-dir` steps, while keeping `C:/...` relative on POSIX systems.
  (Closes [#7058](https://github.com/fallow-rs/fallow/issues/7058))
