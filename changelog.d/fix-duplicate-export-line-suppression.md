### Fixed

- **`// fallow-ignore-next-line duplicate-export` now hides a duplicate export.** The finding suggested this comment, but only `// fallow-ignore-file duplicate-export` worked, and Fallow then reported the line comment as a stale suppression. A comment above one location now removes that location. The finding stays when two or more other locations are still duplicates of each other, and a comment that removes no location is still reported as stale. `// fallow-ignore-next-line` without a rule name also does this, because it hides any finding on the next line.
