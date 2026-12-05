### Fixed

- **Root-relative HTML asset references in workspace or subdirectory apps now resolve against the subpackage `public/` directory.** `crates/graph/src/resolve/root_relative.rs` previously looked up `/...` HTML assets only under `<project-root>/public/`, causing `<script src="/...">` and `<link href="/...">` tags in subdirectory HTML files (such as `web/index.html` or `apps/web/pages/about.html` referencing `apps/web/public/...`) to be reported as unresolved imports and leaving those public assets unreachable.
