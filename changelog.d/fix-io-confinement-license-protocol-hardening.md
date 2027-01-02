### Security

- **Fallow refuses more paths that lead outside the project.** On Windows, a
  project file read stops at a link to a network share or to another volume,
  before Fallow opens the target. On all systems, a cache path with `..` cannot
  leave its base directory. Fallow reads an audit snapshot only from the temporary directory.
- **License checks have strict limits.** Fallow refuses a license token that is
  too large, has an unknown `typ`, or uses a `crit` header. License files and
  piped tokens have a size limit, and `fallow license` does not write through a
  symbolic link.

### Fixed

- **`fallow migrate v4` creates a new config file with the normal permissions.**
  The file was readable only for its owner. It now gets the permissions that
  your system gives to a new file. Fallow still does not replace a file that
  already exists.
- **Report protocol numbers are always valid JSON numbers.** A value that is
  not finite is now absent from the gate outcome.
