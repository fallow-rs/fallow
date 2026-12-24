### Fixed

- **`fallow health --css` no longer reports a `@theme` token that a Tailwind configuration file can read.** A stylesheet loads that file with `@config`, under any name and from any directory. Fallow read only the `plugins` array of a `tailwind.config.*` file in the project root. It now reads each `@config` file. Fallow does not report unused or near-duplicate theme tokens when the file has a plugin, a preset or a theme function, or when Fallow cannot read the file. A token that a literal `theme` names is in use. (Part of [#7333](https://github.com/fallow-rs/fallow/issues/7333))
