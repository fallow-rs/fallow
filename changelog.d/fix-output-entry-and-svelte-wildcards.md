### Fixed

- **Fallow recognizes package exports under nested output directories.** It maps targets such as `dist/esm/hono.js` to `src/hono.ts` when `src/esm/hono.ts` is absent.
- **Fallow checks wildcard exports of Svelte libraries under `src/lib`.** Files outside the library stay eligible for unused file reports.
- **Fallow recognizes default values in Svelte blocks.** It counts references in destructured `each` and `await` defaults and keeps the declared names local.
