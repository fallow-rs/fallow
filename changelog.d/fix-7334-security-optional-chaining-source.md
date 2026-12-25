### Fixed

- **`fallow security` now tracks optional chaining through local variables, destructured request properties, and nested parenthesized chains.** Reads such as `const q = req.query; exec(q?.cmd)`, `const { query } = req; exec(query?.cmd)`, `const { body } = ctx.request; exec(body?.cmd)`, and `exec((req?.query)?.cmd.trim())` now capture their source-backed identifiers and paths (Refs #7334). The extraction cache version moved to 4050 and the security base snapshot cache version moved to 4004 so warm caches rebuild with these facts.
