### Changed

- **A `tailwind.config.*` file that Tailwind 4 does not load is an
  `unused-file`.** Tailwind 4 loads a configuration file only when a stylesheet
  names it with `@config`. A project that moved to Tailwind 4 can keep the old
  file, and Fallow did not report it. Fallow also no longer uses the `content`
  globs and the plugin names of such a file. A `content` glob such as
  `src/**/*.ts` marked each source file as used, so it could hide other unused
  code. You can see new `unused-file`, `unused-export` and
  `unused-dev-dependency` findings, and a gate can fail on them.

  The file stays in use when one of these conditions applies:
  - The project uses Tailwind 3, or Fallow cannot find the Tailwind version.
  - A stylesheet, a source file, a package script, a `tsconfig` path alias, or
    the configuration of Prettier, ESLint, Oxfmt, Oxlint, VS Code or shadcn
    contains the path of the file. Stylesheets that `ignorePatterns` excludes
    are not searched for `@config`.
  - A package declares `@nuxtjs/tailwindcss`, or a second Tailwind before
    version 4.

  Delete the file, or name it with `@config` if the build needs it. (Closes
  [#7337](https://github.com/fallow-rs/fallow/issues/7337))
- **`fallow health --css` reports an unused `@theme` token also when the project
  root has an unloaded `tailwind.config.*` file with plugins.** Fallow reported no
  unused token in such a project. It still reads the file when the root
  `package.json` declares `@nuxtjs/tailwindcss`, because that module loads the
  file by its name. (Closes
  [#7333](https://github.com/fallow-rs/fallow/issues/7333))
