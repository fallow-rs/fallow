### Fixed

- **A failed write of a pull request file exits 2 and keeps the old file.** The GitHub Action and the GitLab template request three files for a pull request comment: the envelope, the decision and the details. On a full disk, Fallow emptied these files, printed a warning and exited 0. The comment still prints.
- **The file of `--json-file` has the exit code of the process.** When Fallow could not write `--output-file` or stdout, the process exited 2, but the JSON file had `exit_code: 0`. A device or a named pipe cannot be corrected.
- **A pull request file and a report option that name the same file are refused.** Before, one of the two reports was lost without a message.
- **`--json-file` accepts a named pipe.** Before, Fallow opened the pipe two times and did not finish.
- **`fallow dead-code` refuses `--sarif-file` with a trace option.** Before, it exited 0, wrote no file and gave no message. The run now exits 2. Remove one of the two options.
- **The GitHub Action and the GitLab template no longer hide a failed report file of `fallow audit`.** On a shallow clone of the default branch, the job passed when Fallow could not write a requested file.
