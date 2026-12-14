### Fixed

- **Stop `client-server-leak` and `server-only-import` reachability at top-level `"use server"` modules.**
  `fallow security` now stops the client import cone at every module with a top-level `"use server"` directive.
  This includes wrapped Server Actions such as `next-safe-action` builders, because Next.js replaces those client imports with RPC stubs.
  Misplaced `"use server"` directives after another statement still stay in the client cone.
  Framework server sinks such as React Router `.server` modules stay flagged.
  Removed the unused `is_server_action_module` export-shape check and bumped `CACHE_VERSION` from 542 to 543.
  (Closes [#6394](https://github.com/fallow-rs/fallow/issues/6394))
