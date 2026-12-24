### Fixed

- **An import with a custom scheme is a virtual module.** A bundler plugin can
  define a scheme, as in `import css from 'directcss:./index.directcss'`.
  Fallow read `directcss:.` as a package and told you to install it. In a
  stylesheet it reported `unresolved-import`. An npm package name cannot contain
  a colon, so Fallow now reports neither. An unknown `node:` module is still
  reported.
  (Closes [#7228](https://github.com/fallow-rs/fallow/issues/7228))
