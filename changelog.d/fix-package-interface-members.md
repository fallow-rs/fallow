### Fixed

- **`unused-class-member` knows the interfaces and base classes of installed
  packages.** Fallow reported a member that only code in a package calls, for
  example `add` in `class MyRouter implements Router` with `Router` from a
  package. It now reads the declaration file of the package. The class keeps the
  members that the interface or the base class names, also through a project
  interface, a type alias or a project base class. A member that the package does
  not name is still reported, for example a key that `Omit` removes. When Fallow cannot read an interface, for example because the
  package is not installed, it reports no public instance member of the class.
  This exception does not apply to an interface whose members a plugin or a
  `usedClassMembers` rule lists.
  (Closes [#7231](https://github.com/fallow-rs/fallow/issues/7231))
