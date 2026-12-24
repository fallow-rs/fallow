### Fixed

- **On Windows, Fallow recognizes an audit process that ended.** `fallow audit` removes old snapshots of the base when their process is gone. The check could not wait for the process, so a process that ended still counted as alive while another program held a handle to it. Its snapshot then stayed in the temporary directory.
