### Fixed

- **A saved `fallow viz` link with `lens=dupes` opens the Duplication lens again.** Version 4.0 stopped accepting `dupes` as an old name for the `duplication` lens, so such a link opened the Overview lens. The map now accepts the old name, and new links keep `lens=duplication`. After you upgrade, run `fallow viz` again to replace older map files.
