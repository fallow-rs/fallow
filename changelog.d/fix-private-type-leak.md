### Fixed

- **Type-aware `private-type-leak` false positives for exported and indirect types.** Exclude types that their declaring module exports (directly, through a renamed export binding, or through a default export) and indirect references to private types declared in another file from `private-type-leak` findings. Public-signature coupling edges and referenced type lists remain unchanged. (#6395)
