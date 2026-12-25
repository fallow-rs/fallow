### Fixed

- **`fallow fix` removes a directive comment together with its statement.** `@ts-ignore`, `@ts-expect-error`, `eslint-disable-next-line`, `oxlint-disable-next-line`, `biome-ignore` and the fallow comments no longer move to the next statement, where they hid or caused an error. (Closes [#7395](https://github.com/fallow-rs/fallow/issues/7395))
