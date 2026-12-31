### Fixed

- **`fallow dead-code` no longer reports the packages of `angular.json` builders
  and build options.** The package of each `builder` is a used dependency, as in
  `@angular-eslint/builder:lint`. So is a package that `styles`, `scripts` or
  `polyfills` names, as a path into `node_modules` or as a module specifier such
  as `@angular/material/prebuilt-themes/azure-blue.css`. A specifier that is also
  the path of a workspace file names no package. A path into `node_modules` in
  `assets` or `stylePreprocessorOptions.includePaths` also credits its package.
  A local builder, such as `./tools/builder:run`, keeps the files of its builder
  collection.
