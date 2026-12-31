### Added

- **A new `fallow setup agent install` stops a coding agent that makes a check weaker.** The command turns on two gates in the Fallow config. `fallow audit` then fails when a change adds a finding to a baseline, adds a suppression, raises a threshold, or removes a security check or a unique constraint.
  The commit gate and `fallow audit` in CI read the same config, so both can fail.
  Pass `--no-guardrails` to skip this step.
  An existing setup does not change. `fallow setup agent status` shows whether each gate is on, and `fallow setup agent install --guardrails` turns them on.
  (Closes [#8051](https://github.com/fallow-rs/fallow/issues/8051))
- **`audit.failOnBaselineGrowth` makes the baselines in your config shrink-only.** `fallow audit` exits 1 when a change adds an entry to a baseline that `baselines` names. The first version of a baseline passes. `--no-fail-on-baseline-growth` turns the key off for one run.
  An older Fallow version rejects the key, so set `minimumVersion` too.
- **The agent commit gate reports weakened checks that no gate enforces.** The `fallow audit` JSON of the gate has a `guardrails` object that lists each signal. Such a signal does not block the commit.

### Changed

- **The guardrail gates ignore changes that a merge of the default branch brings in.** A suppression or a baseline entry that your default branch already has does not fail your branch.

### Fixed

- **The agent commit gate blocks when `audit.failOnWeakening` fails.** The gate script read only the audit verdict, so it skipped a failure of this gate and let the commit run. It now blocks and prints each signal. Run `fallow setup agent install` again to update the script.
