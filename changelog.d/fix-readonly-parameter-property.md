### Fixed

- **`fallow dead-code` no longer reports a class member as unused when the only
  path to it is a `readonly` or `override` constructor parameter property.**
  `constructor(readonly repo: Repo)` declares the property `repo`, as
  `constructor(public repo: Repo)` does. A call such as `this.repo.save()` now
  gives `Repo.save` credit. A call from outside the class, such as
  `service.repo.save()`, gives credit through a `readonly` parameter. Before, only a parameter
  with `public`, `protected` or `private` did.
  A `fallow-ignore-next-line unused-class-member` comment that hid such a
  finding is now a stale suppression, and you can remove it.
- **`fallow dead-code` credits class members through more typed properties.**
  A constructor parameter property without a type annotation takes its type
  from its default value, for example `constructor(readonly repo = new Repo())`.
  A subclass of `Holder<T>` credits members through the property `item: T` when
  `T` has no constraint.
- **`fallow audit --brief` reports a contract change when `override` is the only
  modifier of a constructor parameter.** Such a parameter declares a public
  property, as a `public` parameter does.
