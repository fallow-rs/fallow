### Security

- **API clients enforce HTTPS origins and disable redirects on mutating, custom-header, and Fallow Cloud requests.** Every `fallow-connect` HTTP client now validates the API origin, rejects whitespace, control characters, backslashes, and userinfo, and requires `https://` for non-loopback hosts (affecting `FALLOW_API_URL`, `GITHUB_API_URL`, `GITHUB_GRAPHQL_URL`, and `CI_API_V4_URL` on self-hosted GitLab and GitHub Enterprise Server). Plain `http://` remains accepted for loopback addresses (`localhost`, `*.localhost`, `127.0.0.1`, and `[::1]`). Mutating, custom-header, and Fallow Cloud requests no longer follow HTTP redirects, and `GITHUB_GRAPHQL_URL` must share the scheme, host, and port of the GitHub API URL.

### Fixed

- **`fallow cloud login` clamps device-flow timers, strips terminal control and bidi characters from server error messages, and applies `--pretty` JSON formatting consistently.** Extreme `expiresIn` or `interval` values no longer overflow or busy-loop during device polling, and invalid API URLs fail before creating `--key-out`.
- **`fallow license activate`, `refresh`, `deactivate`, and `coverage setup` honor `$FALLOW_LICENSE_PATH` and handle missing files without a race.** Writing a license file now uses `$FALLOW_LICENSE_PATH` when set, creates missing parent directories, and refuses to fall back to `./.fallow/license.jwt` when `$HOME` is unset. `fallow license deactivate` removes the configured path directly and treats a missing file as absent.
