### Changed

- **The type-aware companion reports the status of each API entry point.** The `api-surface` result now has a `data.entry_points` list with the status, the reason, the owner projects and the entry count of each entry point. Each entry names its entry points in `entry_point_indexes`. The owner projects of an entry point are the projects whose tsconfig names the file. A consumer project that only imports the file no longer adds entries or gaps for it. The wire protocol moves to version 16, so run `fallow type-aware setup` after the upgrade. The review brief does not change yet.
