### Fixed

- **`fallow dead-code` no longer reports SvelteKit route options as unused exports.** Server endpoints (`+server.{ts,js}`) now credit `prerender`, `trailingSlash`, `entries`, and `config`, while page and layout modules (`+page`, `+page.server`, `+layout`, `+layout.server`) now credit `config`.
