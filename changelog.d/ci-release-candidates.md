### Fixed

- **A release candidate checks `minimumVersion`.** A prerelease binary such as
  `4.0.0-rc.1` skipped the check, so it loaded a config that needs a later
  version. It now has the config fields of its own release: it accepts
  `4.0.0` and refuses `4.0.1`.
- **The update notice tells a release candidate user about the final release.**
  It never names a release candidate and never names a lower version.
- **The VS Code extension accepts a release candidate of its minimum version.**
  It refused `4.0.0-rc.1` binaries, because semver orders them before `4.0.0`.
