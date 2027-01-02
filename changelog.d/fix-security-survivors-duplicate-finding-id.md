### Fixed

- **`fallow security survivors` no longer exits with code 2 on a duplicate
  `finding_id`.** When two arguments of one call matched the same category,
  for example both paths of `fs.rename(req.query.from, req.query.to)`,
  `fallow security` reported two candidates with the same `finding_id`. It now
  reports one candidate for each call and category, and prefers the argument
  with untrusted input.
