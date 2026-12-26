### Fixed

- **Workspace apps without `"private": true` can use ancestor dependencies.**
  A workspace package with no entry point, publish allowlist, `publishConfig`,
  or default `index` file now inherits dependencies from ancestor manifests.
  This stops false `unlisted-dependency` and `unused-dependency` findings for
  internal workspace apps.
