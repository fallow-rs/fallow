### Performance

- **A bare `fallow` run starts the git calls of its report while the analyses run.** The next steps and the impact record of a bare run read the default ref of the workspaces, the git check, the project identity and the short HEAD SHA. The report thread started these git processes one after the other after the analyses. A helper thread now starts them when the run starts, and the report reads the results. On three monorepos, a bare run took 30 ms to 50 ms less. The output does not change.
