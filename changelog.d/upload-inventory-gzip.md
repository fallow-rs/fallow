### Changed

- **`fallow coverage upload-inventory` sends a gzip request body.** The Fallow Cloud API accepts an inventory of up to 100 MiB of JSON when the compressed body is at most 25 MiB. Before, the 25 MiB limit applied to the JSON itself, and an inventory of about 62,000 functions reached it. When a custom `--api-endpoint` answers with HTTP 415, the CLI sends the uncompressed body once. The other upload commands do not change. ([#5453](https://github.com/fallow-rs/fallow/issues/5453))

### Fixed

- **`fallow coverage upload-inventory` checks the request size before the upload.** The API closes the connection on a body that is too large, so the upload failed with `Broken pipe (os error 32)` and exit code 7. The command now exits with code 11 before it sends a request. The message gives the size, the limit, and the flags that reduce the inventory (`--include-paths` and `--exclude-paths`). ([#5453](https://github.com/fallow-rs/fallow/issues/5453))
