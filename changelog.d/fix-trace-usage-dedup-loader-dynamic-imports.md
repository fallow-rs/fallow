### Fixed

- **`fallow trace --dependency --usage` now deduplicates dynamic imports expanded from local loader helpers.**
  Dynamic import entries with the same non-empty span and source now produce one `dynamic_import` site.
  This fixes duplicate rows, inflated unresolved counts, and broken cursor pagination.
