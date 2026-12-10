### Fixed

- Include Vitest `globalSetup` modules (including inline projects with their own root and re-exported custom configs), their runtime imports, and Vite `.env` files (root and configured `envDir`) in the mutation result and reach caches (Refs #5533).
- Force sequential `setupFiles` execution in the Vitest mutation companion when user `setupFiles` are present so the coverage and probe runtime always installs first, treat unprobed worker setup files as changed on edit or mutant, and stop caching dry-run entries for incomplete test files (Refs #5533).
