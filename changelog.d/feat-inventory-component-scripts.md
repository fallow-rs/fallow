### Added

- **The function inventory lists the functions of Vue, Svelte and Astro components.**
  `fallow coverage upload-inventory` reads each inline `<script>` block of a `.vue` or `.svelte` file and the frontmatter of an `.astro` file. Each function has its name and its line in the component file. Functions in the template and in an Astro `<script>` are not in the inventory.
  `fallow coverage analyze` and the `cloud` section of `fallow inspect` use the same list, so they pair component functions with production data.
  A component that imports a module now counts as a production importer in `caller_count`.
  To keep components out of the upload, use `--exclude-paths`.
  Production data for these functions needs a version of `@fallow-cli/beacon` later than 0.16.0.
