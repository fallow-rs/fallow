### Fixed

- **Fallow credits packages named by plugin configs that `ignorePatterns` covers.** For example, ignoring `.storybook/**` keeps findings in that folder hidden while addons listed in `.storybook/main.ts` count as used.
  (Closes [#6633](https://github.com/fallow-rs/fallow/issues/6633))
