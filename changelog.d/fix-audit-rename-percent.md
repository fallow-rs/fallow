### Fixed

- **`fallow audit` keeps the findings of a renamed file inherited when the new name contains `%`.** A rename to a name such as `a%20b.ts` reported old findings of that file as introduced, so the `new-only` gate could fail without a new problem. This applied to dead-code, cycle and duplicate-export findings. A new name that contains `:` or `|` had the same defect. (Closes [#7032](https://github.com/fallow-rs/fallow/issues/7032))
