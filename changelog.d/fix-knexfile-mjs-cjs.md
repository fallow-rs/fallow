### Fixed

- **`fallow dead-code` no longer flags `.mjs`/`.cjs` knex migrations, seeds, and files imported only from `knexfile.mjs` as unused.** The knex plugin now treats `knexfile.{mjs,cjs,mts,cts}` as always used and `.mjs`/`.cjs` files under `migrations/` and `seeds/` as entry points. Thanks [@tannn86](https://github.com/tannn86) for the patch.
