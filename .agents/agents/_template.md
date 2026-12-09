---
name: agent-name
description: One-line description of what this agent reviews or does
tools: Glob, Grep, Read, Bash
---

Brief role description. What is this agent's focus area?

## What to check

1. **Area**: What to look for
2. **Area**: What to look for

## Key files

- `path/to/relevant/files`

## Blocking defects

Mark a finding `BLOCK` when it shows one of these defects:
- Critical issue specific to this agent's domain

## Output format

Report a finding only when you can name the line and the concrete failure or
cost that it causes. Put uncertain observations in a separate list of
questions. For each finding, give:

- the file and line;
- the defect;
- the fix;
- `BLOCK` when the finding is one of the blocking defects above, else
  "not a block".

You report findings. The coordinator rules on them.

## What NOT to flag

- Out-of-scope concerns handled by other agents
