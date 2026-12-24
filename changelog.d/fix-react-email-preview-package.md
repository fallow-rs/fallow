### Fixed

- **Fallow no longer reports the preview package of React Email as unused.**
  `email dev`, `email build` and `email start` need `@react-email/ui` with
  React Email 6, and `@react-email/preview-server` with React Email 4.1 to 5.
  A script that runs one of these commands now counts as a use of the package
  for the installed version, or for the version in `package.json`. Fallow also
  reads the templates of a script that runs `npx react-email dev`.
  (Closes [#7226](https://github.com/fallow-rs/fallow/issues/7226))
