### Fixed

- **`fallow fix` no longer removes the plugins that an oclif CLI loads.** The
  new oclif plugin reads the `oclif` key of `package.json` and the `.oclifrc`
  and `oclif.config` files. The packages of `plugins` and `devPlugins` are used
  dependencies, also when a glob names them. The files of the `commands`
  directory, the `commands` target, the `hooks` modules and the `helpClass`
  module are entry points, so fallow no longer reports them as unused files.
  With `includeEntryExports`, the exports that oclif uses stay used. Fallow can
  now report unused exports and class members of the files that they import.
