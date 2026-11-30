### Fixed

- **`--type-aware` keeps a class member that a library calls, also when only a test file calls it.** A class member can implement an abstract member or an interface of a dependency, for example `process` of a `WorkerHost` subclass from `@nestjs/bullmq`. The library calls that member at runtime, so the program has no call of it. With `--production`, Fallow does not count a reference from a test file. Fallow then reported the member as `unused-class-member` with the `retained-abstained` decision, and ignored the contract. Fallow now keeps such a member as `contract-preserved`, as for a member with no reference at all. A required contract, an optional hook of a dependency, and a framework contract of a plugin each keep the member. An optional member of a project contract does not.
  (Closes [#5567](https://github.com/fallow-rs/fallow/issues/5567))
  Thanks [@PedroMartpico](https://github.com/PedroMartpico) for the report.
