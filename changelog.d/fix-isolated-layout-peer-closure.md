### Fixed

- **The caveat `incomplete-peer-dependencies` no longer appears when an isolated install is complete.** pnpm and Bun link a peer that the project does not list only beside the package that needs it. Fallow looked for such a peer only in the `node_modules` of the project, so one used package with such a peer (for example `recharts`, which needs `react-is`) gave the caveat to every unused dependency and stopped the automatic fix. Fallow now also looks beside the package that needs the peer. (Refs [#8156](https://github.com/fallow-rs/fallow/issues/8156))
