### Fixed

- **`fallow dead-code` no longer reports a property write on a local `exports` or `module` binding as an unused export.** A local declaration such as `const exports = {}` shadows the CommonJS `exports` object, so `exports.named = 1` on it is not an export. `fallow audit` gets the same fix. A module-scope `var exports = module.exports` and a UMD factory parameter named `exports` still give CommonJS exports. (Closes [#6307](https://github.com/fallow-rs/fallow/issues/6307))
