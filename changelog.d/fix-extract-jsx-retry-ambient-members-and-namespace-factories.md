### Fixed

- **Accept clean JSX retries on `.js` files without module edges.** Fallow now accepts a clean JSX retry on a `.js` file with no imports or exports. Malformed JSX still reports a parse error.
- **Exempt declaration-only class slots from `unused-class-member`.** Fallow skips members of `declare class`, `.d.ts` classes, and `abstract` method or property slots. Unused concrete members on `abstract class` stay reported. Literal indexed type access (`A['handler']`) now credits the referenced member.
- **Credit class members returned by namespace factory calls.** Namespace factory calls such as `z.string().email()` credit returned class members directly and through barrels. Calls on plain objects do not match imported factories. Fallow rebuilds the extraction and graph caches (`CACHE_VERSION` 4003, `GRAPH_CACHE_VERSION` 4008).
