### Fixed

- **`fallow duplication` now includes the closing `}` line of a copied function.** A copied function previously ended at its last statement, which omitted the last line from `end_line`, `duplicated_lines`, and `minLines` checks, and left the clone fragment incomplete. The duplication token cache version increased because cached entries now store function spans. The first run after the update rebuilds that cache.
