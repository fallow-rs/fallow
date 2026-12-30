### Fixed

- **Command extraction now recognizes imported `node:process` for `process.execPath` and scopes program forwarders out of namespaces.**
  `fallow dead-code` now credits `process.execPath` when code imports `process`
  as a default, namespace, or `{ default as process }` binding from
  `node:process` or `process`. It still rejects other specifiers, non-default
  named imports, and inner-scope shadows. Program forwarders inside a TypeScript
  `namespace` or ambient module block no longer leak into module scope. The
  first run after the upgrade rebuilds the extraction cache.
  (Fixes [#7998](https://github.com/fallow-rs/fallow/issues/7998))
