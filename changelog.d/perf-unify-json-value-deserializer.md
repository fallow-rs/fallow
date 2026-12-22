### Performance

- **The Fallow CLI binary is about 0.9 MB smaller.** Fallow now reads parsed
  JSON values through one deserializer type. This also removes a copy of the
  data for each saved report and each type-aware response that Fallow reads.
