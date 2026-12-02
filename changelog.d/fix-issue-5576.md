### Fixed

- **A scoped `usedClassMembers` rule also matches a class through its project ancestors.**
  Before, `{ "extends": "WorkerHost", "members": ["process"] }` matched only
  a class with `extends WorkerHost` in its own declaration. A subclass of a
  project base class that extends `WorkerHost` still got an
  `unused-class-member` finding for `process`. The `implements` filter had
  the same limit. Now the rule matches when any project ancestor class has
  the `extends` or `implements` clause. This includes a base class that the
  file declares but does not export. The walk follows project classes only
  and stops at a cycle. The built-in framework rules, such as the NestJS
  lifecycle rules, get the same match. The extraction cache version changes,
  because the class data now keeps the heritage clauses of unexported local
  base classes. Thanks [@PedroMartpico](https://github.com/PedroMartpico) for
  the report, and [@1abdala](https://github.com/1abdala) for the first fix in
  [#5712](https://github.com/fallow-rs/fallow/pull/5712).
  (Closes [#5576](https://github.com/fallow-rs/fallow/issues/5576))
