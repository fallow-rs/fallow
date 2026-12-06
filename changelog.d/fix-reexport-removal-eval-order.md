### Fixed

- **`fallow fix` preserves module evaluation order when removing unused re-exports.** Dropping the bare `import` fallback of a removed value re-export now requires an earlier runtime module load in the same file rather than any load anywhere in the file, and checks post-rewrite export lists so an earlier re-export reduced to `type`-only specifiers no longer suppresses a needed module load.
