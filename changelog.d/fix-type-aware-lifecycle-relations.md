### Fixed

- **`--type-aware` keeps the type-aware pass for a class that implements two framework lifecycle interfaces.** A framework contract lists every lifecycle hook of the framework. The companion related each hook to every implemented interface of the contract, also to an interface that does not declare that hook. Fallow then rejected the answer as unrequested evidence and showed only syntactic findings. When the checker shows that only some heritage types have the member, the companion now relates the member only to those types. Inherited and static members count. When the checker cannot show it, for example because a base type of the package does not resolve, the companion keeps every relation as before.
  (Closes [#5552](https://github.com/fallow-rs/fallow/issues/5552))
  Thanks [@PedroMartpico](https://github.com/PedroMartpico) for the report and the first patch.
