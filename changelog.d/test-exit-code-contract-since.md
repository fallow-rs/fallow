### Breaking

- **A job that passed can now exit 2: `fallow health --since` has an invalid value.** A value such as `abc` or `2025-13-45` gave a warning and a report without hotspots. Use a duration (`6m`, `90d`, `1y`, `2w`) or a date (`2025-06-01`). A valid window without commits is still a normal run.
