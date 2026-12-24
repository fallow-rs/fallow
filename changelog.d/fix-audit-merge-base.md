### Fixed

- **`fallow audit --base <ref>` no longer reports the work of the base branch.** The audit read the base findings at the tip of the ref, and the changed files from the merge base. When the base branch moved after the fork, an old finding could fail the gate. The review brief could name an export, a cycle or a zone edge that the branch did not touch. Both sides now use the merge base. The same applies to `FALLOW_AUDIT_BASE` and to the decision surface.
- **The review brief of the MCP server, the Node API and the Rust API treats merged commits of the default branch as inherited.** After a merge of the default branch, the brief named its public exports as added or removed by the change.
