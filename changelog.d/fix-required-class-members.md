### Fixed

- **Fallow keeps class members that an abstract base class or an implemented
  project type requires.** A subclass that implements an `abstract` property,
  getter, or method of a project base class no longer reports that member as
  unused. A class that implements a project type alias, intersection,
  `Required`, `Readonly`, `Pick`, `Omit`, `Record`, namespace interface,
  `export default interface`, or class keeps its required members while
  optional members stay reported.
- **Fallow treats base classes of published classes as public API.** A member
  on an internal base class that a published package class inherits is no
  longer reported as unused.
