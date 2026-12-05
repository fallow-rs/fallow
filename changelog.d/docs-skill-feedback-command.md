### Changed

- **The `fallow` skill routes feedback and feature-request prompts to `fallow feedback`.** The skill description and "When to Use" summary now mention `fallow feedback`, and agent rule 18 tells agents to preview first (`feedback.status: "preview"`) and pass `--yes --confirm <digest>` (or MCP `submit_feedback` with `submit: true` and `confirm`) only after user approval without including source code, secrets, or private names. (Closes [fallow-skills#330](https://github.com/fallow-rs/fallow-skills/issues/330))
