### Fixed

- **`fallow setup type-aware setup` no longer fails after a successful install.** The command installed the companion, then called the old path `fallow type-aware status`, which Fallow 4 rejects. It printed "cannot verify the installed companion with the host" and exited 3. It now calls `fallow setup type-aware status`.
