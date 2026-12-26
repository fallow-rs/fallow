### Added

- **Add `fallow coverage upload-test-intelligence` and `fallow coverage test-cost-report`.**
  `upload-test-intelligence` parses Vitest/Jest JSON, JUnit XML, or generic JSON test timing reports, computes transitive static production reach for each test file, optionally joins `fallow mutation --format json` outcomes, validates Fallow Cloud batch caps, and uploads to `POST /v1/coverage/:repo/test-intelligence`.
  `test-cost-report` fetches `GET /v1/coverage/:repo/test-cost-report` with optional `--commit-sha`, `--quadrant`, and `--limit` filters and renders human or JSON output.
