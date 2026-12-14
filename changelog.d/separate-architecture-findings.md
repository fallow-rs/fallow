### Breaking

- **Run `fallow architecture` for cycles, boundaries and rule pack violations.** The `dead-code` command excludes these findings and rejects the old flags with exit code 2. Bare `fallow` reports separate findings and totals for each command. (Closes [#3293](https://github.com/fallow-rs/fallow/issues/3293))
