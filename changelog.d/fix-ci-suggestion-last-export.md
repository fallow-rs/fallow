### Fixed

- **CI review suggestions for the last export of a module.** Omit the one-line `suggestion` block when removing an unused export would strip the last `import` or `export` statement from a module file (which would otherwise turn the file into a global script in TypeScript), while keeping the review comment text intact.
