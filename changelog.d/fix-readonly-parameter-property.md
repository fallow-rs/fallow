### Fixed

- **`fallow dead-code` no longer reports a class member as unused when the only
  path to it is a `readonly` or `override` constructor parameter property.**
  `constructor(readonly repo: Repo)` declares the property `repo`, as
  `constructor(public repo: Repo)` does. A call such as `this.repo.save()` or
  `service.repo.save()` now gives `Repo.save` credit. Before, only a parameter
  with `public`, `protected` or `private` did.
  A `fallow-ignore-next-line unused-class-member` comment that hid such a
  finding is now a stale suppression, and you can remove it.
