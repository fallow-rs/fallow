### Fixed

- **`@fallow-cli/fallow-node` loader version checks match the published release.**
  The release workflow now updates the embedded `bindingPackageVersion` checks
  in `crates/napi/index.js` alongside `crates/napi/package.json` before packing
  the npm tarball, so `NAPI_RS_ENFORCE_VERSION_CHECK=1` accepts the native
  binding of the same release.
  (Closes [#7283](https://github.com/fallow-rs/fallow/issues/7283))
