### Fixed

- **GitHub and GitLab review comments no longer suggest turning a module into a global script.**
  When removing an unused export would leave the file without an import or
  export, the comment keeps the finding and omits the one-line edit.
  (Closes [#6728](https://github.com/fallow-rs/fallow/issues/6728))
