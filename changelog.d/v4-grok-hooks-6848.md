### Added

- **Check Git commits and pushes in Grok Build (formerly Cursor).** Run
  `fallow setup hooks install --target agent --agent grok` to install the
  hook. Without `--agent`, the installer detects Grok Build from the
  `.cursor/` or `.grok/` directory. If `fallow audit` reports `fail`, the hook
  blocks the command regardless of the exit code of `fallow audit`. The
  agent gets the findings. Other verdicts let the command run.
  If the audit cannot give a verdict, the hook shows a message and lets the command
  run by default. Use `--strict` to block it in this case.
