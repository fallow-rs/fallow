### Fixed

- **Type-aware analysis resolves a relative import with a dot in its file name.**
  For `./user.service`, the companion dropped `.service` as an extension and
  could count the use for `user.ts`. It now tries `user.service.ts` first. This
  applies to Angular and NestJS file names, for example.
- **A type-aware session starts a new checker after a failed update.** The
  session also ignores blank lines, and a closed output pipe ends the companion
  without an error.

### Security

- **The type-aware companion reads fewer files outside the project.** A
  `tsconfig.json` can no longer make it read an `extends` or `references` target
  outside the repository, or a config above 2 MiB. Requests for mutant type
  checks and call evidence refuse a path that a link leads outside the root.
- **A global install of the type-aware companion no longer opens its shared
  `node_modules` directory.** The checker can read only the compiler and the
  packages that the compiler depends on.
- **A session request without a line end stops at the 8 MiB limit.** The
  companion buffered such a request completely before it checked the size.
