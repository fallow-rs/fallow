### Fixed

- **SARIF alerts keep their 3.x identity when a path has a character that a URI escapes.**
  Examples are a space, `#`, `%`, `?`, `;` and each non-ASCII character.
  Versions 4.0.0 through 4.1.0 hashed the escaped URI of such a path. GitHub
  code scanning then closed the alert, lost its dismissal and opened a new
  alert. `tools.fallow.fingerprint/v1` and `primaryLocationLineHash/v1` now
  have the same values as in fallow 3.x. When you upgrade from a version in the
  range 4.0.0 through 4.1.0, GitHub closes and opens the alerts of such paths
  one more time. All other paths keep their fingerprints, and
  `artifactLocation.uri` stays escaped.
