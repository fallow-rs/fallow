### Fixed

- **`fallow coverage analyze --cloud` no longer attaches shifted named cloud rows to unrelated local functions.** Positional fallback now rejects distinct explicit identifier names while preserving anonymous, callback, and normalized member matches. The cloud join also drops positional fallback matches when a local function already has an exact match.
