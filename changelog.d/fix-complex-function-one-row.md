### Fixed

- **The text reports show a complex function one time.** A function over
  several limits had one row for each limit in the human, Markdown and GitHub
  job summary reports of `fallow health` and `fallow audit`, and in the job
  summary of bare `fallow`. It now has one row with a mark at each limit. The
  `worse-than-base` and `gate-exemption` lines of `fallow audit --format
  compact` and the complexity lines of `fallow inspect --format compact` also
  name a function one time. `fallow health --top 5` shows five functions and
  says how many it leaves out. The JSON, SARIF and CodeClimate reports do not
  change.
