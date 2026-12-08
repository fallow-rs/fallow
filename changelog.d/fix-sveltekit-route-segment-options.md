### Fixed

- **`fallow dead-code` no longer reports SvelteKit route options as unused exports.** The SvelteKit plugin now builds page, layout, and `+server` route export tables from one shared macro hierarchy. Server endpoints (`+server.{ts,js}`) now credit `prerender`, `trailingSlash`, `entries`, and `config`. Page and layout modules now credit `config`, and page and layout components credit `snapshot`.
