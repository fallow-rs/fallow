### Performance

- Fallow stores all importer lists in one array. This reduces heap allocations when Fallow builds or loads the module graph.
