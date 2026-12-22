### Performance

- **The Fallow CLI binary is about 0.9 MB smaller.** Fallow now reads most
  parsed JSON values through one deserializer type. Code that cloned a value
  first no longer makes that clone. Code that moved a value now copies its
  strings.
