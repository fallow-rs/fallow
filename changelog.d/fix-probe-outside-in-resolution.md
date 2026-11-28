### Fixed

- **A shell helper path that leaves the project and comes back is not followed.** A path such as `../other/../app/scripts/build.sh`, or a `cd` to such a directory, was followed only when `../other` existed. Each step of a path with `..` must now stay inside the project root, so the answer no longer depends on an entry outside the project.
- **A tsconfig reference that leaves the project and comes back is not a workspace.** A `references` entry such as `../other/../app/pkg` became a workspace only when `../other` existed. Each step of a reference must now stay inside the project root.
- **Override analysis reads lockfiles only inside the project.** A `pnpm-lock.yaml`, `package-lock.json`, `npm-shrinkwrap.json`, `bun.lock`, `bun.lockb`, `yarn.lock` or `pnpm-workspace.yaml` at the root that links out of the project now counts as missing, whether its target exists or not. The read itself must stay inside the project scope.
