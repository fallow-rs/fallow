### Fixed

- **`unused-class-member` reports a class with a named and a default export once.**
  `export class Widget {}` with `export default Widget` gave each unused member twice, as `Widget.unused` and `default.unused`.
  A use through one name also did not credit the other name, so a used member could appear as unused.
  Fallow now treats all export names of one class as one class, and reports under the named export.
  ([#5618](https://github.com/fallow-rs/fallow/issues/5618))
