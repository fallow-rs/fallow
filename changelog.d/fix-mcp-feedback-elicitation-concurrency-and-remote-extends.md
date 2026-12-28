### Fixed

- **MCP `feedback` confirms submissions through form elicitation.** When a
  client declares form elicitation, `feedback` with `submit: true` shows the
  repository, issue title, and full body in a confirmation form before calling
  `gh issue create`. When a client does not support form elicitation, the
  server starts no `gh` process and returns `submitted: false` with the
  prefilled `new_issue_url`.
- **Direct MCP tools and `code_execute` share concurrency limits.** Direct
  typed calls now check the abandoned-call queue limit (`FALLOW_MCP_QUEUE_FULL`
  with retry guidance), and direct typed calls and `code_execute` share one
  active concurrency semaphore of 4 slots.
- **MCP `allow_remote_extends` requires server environment opt-in.** Direct
  tool calls and Code Mode host calls that pass `allow_remote_extends: true`
  fail with `FALLOW_MCP_REMOTE_EXTENDS_DISABLED` before any network request
  unless the server environment sets `FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1` (or
  `true`).
