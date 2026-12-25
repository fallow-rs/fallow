### Fixed

- **MCP `code_execute` now honors `FALLOW_MCP_MAX_OUTPUT_BYTES` and reports cached byte counts for repeated `fallow.all` calls.** Setting `FALLOW_MCP_MAX_OUTPUT_BYTES` sets both the default and upper output byte cap for `code_execute` (clamped to `1024..=4000000`), repeated batch calls report their cached `output_bytes`, over-limit recovery hints reflect whether the called tool accepts `max_output_bytes`, and the `inspect` and `code_execute` tool guides document query return shapes, filter semantics, and output limits.
