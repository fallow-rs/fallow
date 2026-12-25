### Fixed

- **Skip unreachable config files in unused-export analysis.** `unused-file` analysis already skips tooling config files such as `vite.config.ts` when their plugin is inactive. When an unreachable file referenced an export of such a config file (for example via `typeof import('./vite.config')`), Fallow previously reported a false `unused-export` error on `default`.
