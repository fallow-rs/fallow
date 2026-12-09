---
paths:
  - ".github/workflows/release.yml"
  - ".github/workflows/scorecard.yml"
  - ".github/zizmor.yml"
---

# Release workflow security boundary

- `docs/development/release-security.md` documents the job boundaries and the
  credential rules. Read its "Job boundaries" and "Invariants" sections before
  you change the workflow. Search it for the other sections that you need.
- Preserve the separation between preparation jobs and credential-bearing
  publication jobs.
- Keep Git tag creation and post-publication pin updates in the maintainer
  release workflow.
- Update the shared release-security reference when an invariant changes.
