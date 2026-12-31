### Changed

- **`fallow security` reports `weak-crypto`, `insecure-randomness` and `postmessage-wildcard-origin` by default only with source evidence.** On new test projects, most of these findings needed no fix, for example an MD5 hash that S3 requires. To keep the previous report, list the three codes in `security.candidates`, or use `--candidates`.
