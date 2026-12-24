### Fixed

- **The Action shows each finding that fails an audit.** `fallow audit` can fail on a file outside the changed file list, for example on an export whose last import the change removed. `fallow report --changed-files` removed this finding from the audit report, so the job summary and the annotations did not show it. The command now keeps each finding of an audit report, because the audit already limits its findings to the change.
  (Closes [#7529](https://github.com/fallow-rs/fallow/issues/7529))
