### Performance

- **Import resolution caches `tsconfig.json` scope matchers and project references.** In monorepos with TypeScript project references, import resolution previously recompiled `include` and `exclude` globs for each source file. It also checked referenced config paths again for each file. Each resolution session now caches the compiled scope matchers, existing reference paths, and nearest `tsconfig.json` per directory. The analysis output does not change.
