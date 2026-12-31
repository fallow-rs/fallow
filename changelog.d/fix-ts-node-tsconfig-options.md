### Fixed

- **`fallow dead-code` no longer reports a package that the `ts-node` options of a tsconfig name.** `fallow fix` removed it, and `ts-node` then stopped at startup. For `"ts-node": { "require": ["tsconfig-paths/register"] }`, the TypeScript plugin now credits `tsconfig-paths`. It also credits the `compiler`, such as `ts-patch/compiler`, the `transpiler`, and the helpers package, `@swc/helpers` with SWC or else `tslib`, when `importHelpers` is on for `ts-node`. The options can also be in a config that the tsconfig extends. A relative path is a used file.
