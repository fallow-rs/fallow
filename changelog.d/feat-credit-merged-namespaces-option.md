### Added

- **Optional `creditMergedNamespaces` config option.** Set `"creditMergedNamespaces": true` (default `false`) to credit an exported type-only namespace (`export declare namespace X`) when a same-name value export (`X`) in the same file is used. When `X` is unused as both a value and a type, both halves still report. Standalone namespaces and non-namespace type exports (`export type X`, `export interface X`) do not change. `CACHE_VERSION` bumps to 4062 so warm caches record type-only namespace facts. (Closes [#7196](https://github.com/fallow-rs/fallow/issues/7196))
