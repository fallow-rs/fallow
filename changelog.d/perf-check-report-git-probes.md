### Performance

- **`fallow dead-code` starts the git calls of its next steps while the analysis runs.** With JSON output, the next steps read the default ref of the workspaces and the git check. The analysis now starts these git processes on a helper thread, as a bare run does, so the report does not wait for them. On `TanStack/query`, `fallow dead-code --no-cache` took about 20 ms less. The output does not change.
