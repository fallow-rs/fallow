### Fixed

- **The Fallow skill states the arguments of `fallow fix` and `fallow feedback`.**
  `fix` has no rule filter, and `feedback` takes the whole message as one
  quoted argument. Agents guessed other forms, which Fallow rejected. The skill
  also tells an agent without a shell to use the MCP tools.
