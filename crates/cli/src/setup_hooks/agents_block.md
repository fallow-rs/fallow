## Fallow checks

Use fallow for code-quality, cleanup, and setup tasks in this repository. Fallow checks the changed code before each `git commit` and `git push`. `fallow setup agent install` adds a `PreToolUse` hook for Claude Code and Codex and a `beforeShellExecution` hook for Grok Build (formerly Cursor). Each hook blocks the command when the audit exits 1: the verdict is `fail`, or an enforced gate in `gate_outcomes` failed. When no hook runs the gate, run `fallow audit --format json --quiet --explain --gate-marker agent` before each commit and push. If the verdict is `fail`, fix the reported findings before you try again. @@RUNTIME_ERROR@@

Do not make a check weaker to pass it. The report lists each weakened check and each new baseline entry in `guardrails`. When the `guardrail-weakening` or `baseline-growth` gate fails, fix the code and undo each change that the report names. Do not change the fallow config, a baseline or the hook to pass. If the change is necessary, stop, and tell the user the file, the signal and the reason. When a signal has `enforced: false`, the command still runs: tell the user about the signal.

Audit defaults to `gate=new-only`: only findings introduced by the current changeset affect the verdict. Inherited findings on touched files are reported under `attribution` and annotated with `introduced: false`, but do not block the commit. @@GATE_ALL@@ to gate every finding in changed files.

The `fallow` skill has the task map and the rules for edits, cleanup, and complexity findings. `fallow setup agent install` writes that skill. Without skills, read the same task map from `fallow schema` (`task_matrix`).
