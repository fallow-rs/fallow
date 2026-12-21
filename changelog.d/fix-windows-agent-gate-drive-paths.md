### Fixed

- **Agent commit gate follows Windows drive-letter paths.** On Windows shells (Git Bash, MSYS2, and Cygwin), the agent gate treats paths such as `C:/repo` and `C:\repo` as absolute in `cd`, `git -C`, chained commands, and `--git-dir` steps. On POSIX systems, `C:/...` stays relative.
  (Closes [#7058](https://github.com/fallow-rs/fallow/issues/7058))
