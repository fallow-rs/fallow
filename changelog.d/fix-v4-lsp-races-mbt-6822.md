### Fixed

- **Editor diagnostics resume when a required config appears.** The language
  server keeps changes that arrive while it checks the workspace root or
  config. It also checks file timestamps after reading unparsed files such
  as `package.json`, so a concurrent write cannot make new content look old.
