### Fixed

- **`fallow coverage analyze --cloud` no longer attaches shifted named cloud rows to unrelated local functions.** Positional fallback now rejects distinct explicit identifier names and opposite accessor kinds while preserving anonymous, callback, and normalized member matches. The cloud join also drops uncertain positional fallback matches when a local function already has an exact match.
