### Changed

- **A refused GitHub or GitLab token now exits 3 in `fallow ci`.** A 401
  answer, and a 403 answer that is not a rate limit, exited 7 before. Exit 7
  now means a network failure, a rate limit or a server error.
  `fallow license refresh` without a license or a key also exits 3.

### Fixed

- **`fallow similar-code <dir> --top N` returns the top N pairs in the
  directory.** Before, Fallow selected the top N pairs of the project and then
  removed the pairs outside the directory.
- **`fallow similar-code cache clear --yes` exits 3 when the companion is not
  installed.** The other `similar-code` commands already did this.
- **`fallow cloud login --format json` exits 2 at once without a terminal.**
  Before, the command printed nothing on stdout until the login code expired.
  Run the login in a terminal, or set `FALLOW_API_KEY`.

### Security

- **`fallow feedback` redacts Fallow API keys and more credentials.** The
  preview and the issue URL no longer contain Fallow keys, `Authorization`
  and `Basic` credentials, or the values of `*_KEY=`, `*_TOKEN=` and
  `password=`.
- **Error messages no longer repeat your API key or token.** Fallow replaces
  the credential with `***` when a GitHub, GitLab or Fallow Cloud error answer
  contains it.
