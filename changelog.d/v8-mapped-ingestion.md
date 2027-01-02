### Performance

- **`fallow health --coverage` reuses range lookups across V8 dumps.** When consecutive runs of the same mapped script have identical block boundaries, Fallow adds their hit counts before indexing the ranges.
