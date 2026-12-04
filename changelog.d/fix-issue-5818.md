### Fixed

- **A `boundary-violation` that a re-export causes names the `export ... from` line.** The finding named line 1 of the module. A `// fallow-ignore-next-line boundary-violation` comment above the re-export, which the `suppress-line` action suggests, did not suppress it. The finding now names the line of the re-export, so the comment suppresses it. (Closes [#5818](https://github.com/fallow-rs/fallow/issues/5818))
