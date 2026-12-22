### Changed

- **A refused GitHub or GitLab token now exits 3 in `fallow ci`.** This covers
  a 401 answer, and a 403 answer that is not a rate limit. Both exited 7
  before. Exit 7 now means a network failure, a rate limit or a server error.
- **`fallow license refresh` exits 3 when it has no usable credential.** This
  covers a missing license, and a license or API key that Fallow Cloud
  refuses. Both exited 7 before.

### Fixed

- **`fallow similar-code <dir> --top N` returns the top N pairs in the
  directory.** Before, Fallow applied the cap to the whole project first. A
  directory with a `..` part, such as `src/api/../lib`, now also works.
- **`fallow similar-code cache clear --yes` exits 3 when the companion is not
  installed.** The other `similar-code` commands already did this.
- **`fallow cloud login --format json` exits 2 at once without a terminal.**
  Before, the command printed nothing on stdout until the login code expired.
  Run the login in a terminal, or set `FALLOW_API_KEY`.

### Security

- **`fallow feedback` redacts Fallow API keys and more credentials.** It also
  redacts `Authorization` and `Basic` credentials, and the values of `*_KEY=`,
  `*_TOKEN=` and `password=`. This applies to the preview and the issue URL.
- **Error messages no longer repeat your API key or token.** A GitHub, GitLab
  or Fallow Cloud answer can contain the credential. Fallow then prints `***`,
  also for a percent-encoded or JSON-escaped copy.
