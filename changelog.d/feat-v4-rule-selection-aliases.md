### Added

- The GitHub Action and GitLab template accept the new rule and analysis inputs. Use `only-rules` or `skip-rules` to select findings by report code. Use `only-analyses` or `skip-analyses` to select analyses.
- `fallow migrate v4` previews and updates Fallow commands in package scripts, GitHub workflows and GitLab CI. It also updates Action inputs and GitLab variables. It leaves commands that mix dead-code and architecture flags unchanged and reports them for manual review.
