### Fixed

- **Fallow keeps class members that an abstract base class requires.** A
  subclass that implements an `abstract` property, getter, or method of a
  project base class no longer reports that member as unused.
