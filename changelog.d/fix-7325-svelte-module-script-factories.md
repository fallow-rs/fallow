### Fixed

- **Svelte `<script module>` factory imports and locals now credit class members used in the instance script and markup.** An instance script can now call a static factory imported in `<script module>` and read members on a factory local initialized in `<script module>`, while instance-script declarations continue to shadow module-script names. The extraction cache version increased to `4058`. Closes #7325.
