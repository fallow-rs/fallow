### Fixed

- **The order of `undeclared-workspace` entries no longer depends on the file
  system.** These entries of `workspace_diagnostics` had the order in which the
  file system lists the folders, so one project gave different report bytes on
  two machines. They now have the order of their paths.
