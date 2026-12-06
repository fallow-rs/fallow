### Performance

- **Member propagation indexes semantic facts in one pass.** Previously, each propagation pass scanned every resolved module and copied matching facts into temporary vectors. `MemberPassIndexes::build` now indexes all member-propagation facts once, skips empty passes early, avoids extra `ExportKey` allocations when walking re-export origins, and memoizes typed property and instance-chain lookups. On a large TypeScript monorepo, `fallow dead-code --no-cache` median wall time dropped by about 30 ms (-7.5%, 15 interleaved rounds). The output does not change.
