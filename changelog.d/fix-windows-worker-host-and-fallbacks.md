### Fixed

- **On Windows, type-aware analysis finds the API entry points of a package.** It did not read the nearest `package.json` of a TypeScript project. Type coupling was then partial with the reason `no-api-entry-point`, and `--type-aware-require complete` failed.
- **On Windows, a Module Federation `exposes` target can be an absolute path.** Fallow ignored a target with a drive, such as `C:/repo/packages/shared/button.js`, and reported the file as unused.
