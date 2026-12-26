### Fixed

- **Fallow compares with the previous baseline before it saves a replacement.** A missing comparison file gives exit code 2. A failed or skipped regression check keeps the saved counts, even with `--report-only`. For dead code, architecture and duplication, Fallow saves the complete set of findings after the comparison.
- **The regression gate excludes the saved counts of unrelated rules.** Different count settings give exit code 2. With `--only-rules` or `--skip-rules`, ambiguous counts in older files can also give exit code 2. Save new counts with `--save-regression-baseline` and the same options.
- **The GitHub Action and GitLab template use every line of the extra arguments.** A gate on a later line can now fail a job. A line that starts with `#` supplies arguments and can cause exit code 2.
