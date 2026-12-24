### Fixed

- **A stylesheet import through an alias selects the correct file.** Fallow
  could select a script or a Sass partial that the build does not load, or no
  file. It then reported a used stylesheet as `unused-file`, or a used package
  as `unused-dependency`.
  - A Sass import finds the partials behind a `workspace:` dependency alias and
    a Vite alias, also for a package name without a scope.
  - A plain CSS import through a tsconfig `paths` alias does not select a Sass
    partial.
  - A CSS import without an extension selects `theme.css` and not a `theme.ts`
    next to it.
  - A CSS import reads the `style` export of a package, and not the `sass` or
    `svelte` export. It also reads the `style` field of a package without an
    `exports` map.
  - A Sass import finds a file or a directory whose name starts with an
    underscore, for example `_base/_index.scss` for `@use "./_base"`.
  - An `@plugin` in a `.css` or `.scss` file does not select the `sass` or
    `style` export of a package.

  You can see new `unresolved-import` findings for a stylesheet import in three
  cases. The build does not load these files either:
  - The only match for a plain CSS import is a Sass partial, for example
    `@import "@styles/theme"` with only `_theme.scss`.
  - The package has only a `sass` export for the path of a plain CSS import, and
    no `style` or default export.
  - The only match is a script or a component file, for example a package whose
    only entry is `index.js`.

  (Closes [#7278](https://github.com/fallow-rs/fallow/issues/7278))

- **A stylesheet of an undeclared package is an `unlisted-dependency`.** When
  `kit` was installed and no `package.json` declared it, two forms gave no
  finding: `@import "kit/kit.css"` in a stylesheet, and
  `import "kit/kit.css"` in a script. Such a package is present only because
  another package needs it, so an update can remove it.

  You can see new `unlisted-dependency` findings, and a gate can fail on them.
  Add the package to `package.json`, or add its name to `ignoreDependencies`.
  Fallow reports only a package that the import names. It does not report a
  package that a stylesheet in `node_modules` imports.

  (Refs [#7278](https://github.com/fallow-rs/fallow/issues/7278))
