### Fixed

- **`fallow fix --production` keeps exports that runnerless test files import.** Runnerless projects do not seed `node --test` files as entry points. The production safety scan now protects exports that unseeded test roots and their reachable test helpers import or re-export. Unrelated dead exports stay fixable.
