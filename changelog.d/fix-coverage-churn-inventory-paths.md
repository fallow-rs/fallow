### Fixed

- **`fallow coverage upload-inventory` sends churn only for the files of the inventory.** The `churnByPath` map had an entry for each file that git changed in the churn window, also for tests, docs, deleted files and paths that `--exclude-paths` or the ignore rules skip. On a large repository with full git history, these entries pushed the request body over the 25 MiB limit of the API, and the upload failed with HTTP 413. Now each `churnByPath` key is the `filePath` of an uploaded function. ([#5522](https://github.com/fallow-rs/fallow/issues/5522))
