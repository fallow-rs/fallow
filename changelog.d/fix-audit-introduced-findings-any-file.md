### Fixed

- **`fallow audit` reports every dead-code finding that a change introduces, in any file.** The `new-only` gate now fails when a change removes the last use of a dependency, a type, an enum member or a class member in a file that the change does not touch. Before, only unused files and unused exports had this rule, so such a change passed the audit and `fallow dead-code` failed after the merge. Old findings outside the changed files stay out of the report.
