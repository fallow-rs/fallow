### Fixed

- **Traces and `inspect` warn when the import graph is incomplete.** Fallow could report an unused export or dependency when it missed an import. Check `reachability_caveats` and the paths in `unread_sources` before you remove code. Export, member, import path and call chain traces also name unread sources in `reason`.
