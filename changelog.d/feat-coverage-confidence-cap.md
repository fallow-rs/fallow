### Added

- **`fallow coverage analyze --cloud` applies `confidence_cap` and lists `unknown_project` candidates.** When Fallow Cloud sends a `confidence_cap` header, the CLI caps cold-code finding confidence at `confidence_cap.max`. Lower confidence levels, tracking states, and verdicts do not change. JSON output exposes the optional `summary.confidence_cap` object, and human output prints the cap reasons. On HTTP 404 with `unknown_project` (or legacy `repo_not_found`), the CLI lists known candidate project names when returned.
  (Closes [#6371](https://github.com/fallow-rs/fallow/issues/6371))
