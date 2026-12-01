### Fixed

- **`fallow dead-code --unused-class-members` credits methods called on a new instance through a namespace import (`new ns.Class().method()`).**
  `member_chain_name` and `receiver_root_span` now traverse static-member constructor callees and resolve namespace shadowing, so used methods instantiated via `import * as` or `export *` barrels are not reported as unused.
  (Closes [#5619](https://github.com/fallow-rs/fallow/issues/5619))
