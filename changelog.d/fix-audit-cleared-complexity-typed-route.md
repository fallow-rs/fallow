### Fixed

- **The MCP `audit` tool and the Node `audit` binding now return `cleared_complexity`.**
  `fallow audit --format json` reported the facts about a cleared complexity
  finding, but the typed audit route did not. The MCP server and the Node
  bindings use that route, so their audit JSON had no `cleared_complexity`
  object. Both routes now use one comparison and return the same object.
