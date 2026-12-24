### Fixed

- **`fallow security` keeps the source of a second `const` with a default.** `const raw = req.query.next; const next = raw || "/"` now keeps the source of `raw`. The same applies to `??`, the branches of a ternary, text methods and `searchParams.get(..)`. A property of request data, such as `body.url` after `const body = await request.json()`, keeps the source too.
