### Fixed

- **`fallow security` no longer reports a sink argument that resolves to a constant.**
  Before, the `path-traversal` and `sql-injection` rows reported values such as `fs.readFileSync(logoPath)` after `const logoPath = path.join(process.cwd(), 'public/logo.png')` in a function, and `sql.raw(table)` inside `if (table === 'smart_search')`.
  Now a `const` in a function or a block keeps its value for the sink checks, as a module-scope `const` did already.
  A value built only from literals, constants, a literal-only conditional such as `desc ? 'DESC' : 'ASC'`, and trusted path bases is not reported.
  An `if (name === <literal>)` test fixes `name` in its consequent.
  The guard does not apply in the `else` branch, in a nested function, or under an inner declaration of the same name.
  A write to the name anywhere in the file, or a `var` declaration of it, turns off both rules for that name.
  The change applies to every tainted-sink row, because all rows share the argument check.
  The extraction cache version goes to 522, so each file is extracted again.
  (Closes [#5399](https://github.com/fallow-rs/fallow/issues/5399))
