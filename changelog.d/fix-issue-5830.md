### Fixed

- **A named or default re-export through a barrel reports a `boundary-violation`.** An `export { x } from '../barrel'` did not trigger a finding when the barrel re-exported `x` from a forbidden zone, while `import { x } from '../barrel'` did. The finding now traces the re-exported name to its origin module, names the barrel in `via_path`, and anchors on the re-exported specifier line so `// fallow-ignore-next-line boundary-violation` suppresses it. (Closes [#5830](https://github.com/fallow-rs/fallow/issues/5830))
