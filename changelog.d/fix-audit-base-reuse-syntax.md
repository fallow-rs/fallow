### Fixed

- **`fallow audit` no longer reports a new finding as inherited when a change only touches syntax such as `?.`.** The audit skips the analysis of the base when a changed file has the same code tokens at both sides. Some syntax has no token: `?.`, `!`, `#private` names, class member modifiers, JSX text and type operators. A change from `a.b` to `a?.b` could raise the complexity above the limit, and the `new-only` gate passed. The audit now also compares the syntax trees. A change of comments or whitespace still skips the analysis of the base.
