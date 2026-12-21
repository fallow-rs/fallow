### Fixed

- **`fallow health --min-score` and the programmatic health API reject non-finite and out-of-range thresholds before analysis.** Both surfaces require a finite number between `0` and `100` and exit with code 2 on invalid values.
- **Full `fallow health --css` scans report near-duplicate Tailwind `@theme` and CSS-in-JS tokens.** CSS analytics now reads `css_deep` explicitly and uses canonical pair keys so comment-only edits do not mark unchanged drift as introduced.
- **Per-class suppressions in Vue and Svelte `<style scoped>` blocks filter each class occurrence independently.** Unsuppressed siblings and repeated selectors stay reported, and `audit --gate new-only` keeps unchanged siblings inherited when a sibling is suppressed.
