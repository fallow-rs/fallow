### Breaking

- **A job that passed can now exit 2: `minTokens` is 0.** `duplication.minTokens: 0` and `fallow duplication --min-tokens 0` found no clone, so the duplication gate passed on every project. The smallest value is now 1. To turn duplication off, set the `code-duplication` rule to `off`.
